//! Image recording uses one source-region/affine-quad contract for decoded
//! images, repeats, slices and sprites. Quota admission precedes publication.
use super::{
    super::{
        command_ir::{AdvancedShapeOp, CachedImageDraw, DrawItem, DrawRun, DrawSegment},
        state_stack::{Fitted, GpuStateStack, NotSnapped},
    },
    DrawBatcher, RecordTarget,
};
use crate::resources::generation::Generation;
use crate::resources::texture_cache::{
    TILE_APRON, TextureCache, TextureKey, TextureLoadError, TileLayout,
};
use flui_foundation::geometry::{Matrix4, Rect};
use flui_painting::{
    paint::BlendMode,
    paint::Paint,
    paint::{ColorFilter, FilterQuality, Image, ImageRepeat},
    styling::Color,
};

/// A sprite's quad: each sprite carries a transform of its own beside the stack's, which the
/// grid does not hold, so an atlas draws between pixels (ADR-0425 §4).
const SPRITE: Result<Fitted, NotSnapped> = Err(NotSnapped::Grid);

#[derive(Clone, Copy)]
pub(crate) struct ExternalTexturePlacement {
    pub dst: Rect<f64>,
    pub src: Option<Rect<f64>>,
    pub opacity: f32,
}

#[derive(Clone)]
struct TileAxis {
    current: f64,
    end: f64,
    step: f64,
    repeat: bool,
}
impl TileAxis {
    fn try_new(start: f64, end: f64, origin: f64, step: f64, repeat: bool) -> Option<Self> {
        if ![start, end, origin, step, end - start]
            .into_iter()
            .all(f64::is_finite)
            || end <= start
            || step <= 0.0
        {
            return None;
        }
        let current = if repeat {
            origin + ((start - origin) / step).floor() * step
        } else {
            origin
        };
        if !current.is_finite() || (repeat && (current > start || start - current >= step)) {
            return None;
        }
        Some(Self {
            current,
            end,
            step,
            repeat,
        })
    }
}
impl Iterator for TileAxis {
    type Item = Result<(f64, f64), ()>;
    fn next(&mut self) -> Option<Self::Item> {
        if self.current >= self.end {
            return None;
        }
        let start = self.current;
        let end = (start + self.step).min(self.end);
        if end <= start || !end.is_finite() {
            self.current = self.end;
            return Some(Err(()));
        }
        self.current = if self.repeat { end } else { self.end };
        Some(Ok((start, end)))
    }
}

struct ImageQuad {
    origin: [f32; 2],
    x: [f32; 2],
    y: [f32; 2],
    bounds: Rect<f64>,
}
impl ImageQuad {
    /// The quad of `dst` under `matrix`. `placed` is `dst` through the grid: a fitted
    /// destination is drawn at its device rectangle, so the source maps onto whole pixels and
    /// an image at one texel per pixel is sampled at texel centres; a destination that is not
    /// snapped keeps its true corners (ADR-0425 §4).
    fn try_new(
        matrix: Matrix4,
        dst: Rect<f64>,
        placed: Result<Fitted, NotSnapped>,
    ) -> Option<Self> {
        if !valid_affine(matrix) || !valid_rect(dst) {
            return None;
        }
        let corners = match placed {
            Ok(fitted) => {
                let device = fitted.device();
                [
                    [device.left(), device.top()],
                    [device.right(), device.top()],
                    [device.right(), device.bottom()],
                    [device.left(), device.bottom()],
                ]
            }
            Err(_between_pixels) => {
                let map = |x, y| <[f64; 2]>::from(matrix.transform_point(x, y));
                [
                    map(dst.left(), dst.top()),
                    map(dst.right(), dst.top()),
                    map(dst.right(), dst.bottom()),
                    map(dst.left(), dst.bottom()),
                ]
            }
        };
        let origin = corners[0];
        let x = [corners[1][0] - origin[0], corners[1][1] - origin[1]];
        let y = [corners[3][0] - origin[0], corners[3][1] - origin[1]];
        if !corners
            .into_iter()
            .flatten()
            .chain(x)
            .chain(y)
            .all(|v| v.is_finite() && v.abs() <= f64::from(f32::MAX))
        {
            return None;
        }
        let origin = origin.map(|v| v as f32);
        let x = x.map(|v| v as f32);
        let y = y.map(|v| v as f32);
        if f64::from(x[0]) * f64::from(y[1]) - f64::from(x[1]) * f64::from(y[0]) == 0.0 {
            return None;
        }
        // The replay crop follows the narrowed quad sent to the GPU.
        let narrowed = [
            origin,
            [origin[0] + x[0], origin[1] + x[1]],
            [origin[0] + x[0] + y[0], origin[1] + x[1] + y[1]],
            [origin[0] + y[0], origin[1] + y[1]],
        ];
        if !narrowed.into_iter().flatten().all(f32::is_finite) {
            return None;
        }
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for [x, y] in narrowed {
            let x = f64::from(x);
            let y = f64::from(y);
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
        }
        Some(Self {
            origin,
            x,
            y,
            bounds: Rect::from_ltrb(bounds[0], bounds[1], bounds[2], bounds[3]),
        })
    }
    /// The part of this quad between the fractions `[x0, y0, x1, y1]` of its two edges:
    /// the parts of one quad cut at the same fractions share their edges.
    fn part(&self, fractions: [f64; 4]) -> Option<Self> {
        let [fx0, fy0, fx1, fy1] = fractions;
        let at = |fx: f64, fy: f64| {
            [
                f64::from(self.origin[0]) + fx * f64::from(self.x[0]) + fy * f64::from(self.y[0]),
                f64::from(self.origin[1]) + fx * f64::from(self.x[1]) + fy * f64::from(self.y[1]),
            ]
        };
        let corners = [at(fx0, fy0), at(fx1, fy0), at(fx1, fy1), at(fx0, fy1)];
        if !corners.into_iter().flatten().all(f64::is_finite) {
            return None;
        }
        let mut bounds = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for [x, y] in corners {
            bounds[0] = bounds[0].min(x);
            bounds[1] = bounds[1].min(y);
            bounds[2] = bounds[2].max(x);
            bounds[3] = bounds[3].max(y);
        }
        let origin = corners[0];
        Some(Self {
            origin: origin.map(|v| v as f32),
            x: [
                (corners[1][0] - origin[0]) as f32,
                (corners[1][1] - origin[1]) as f32,
            ],
            y: [
                (corners[3][0] - origin[0]) as f32,
                (corners[3][1] - origin[1]) as f32,
            ],
            bounds: Rect::from_ltrb(bounds[0], bounds[1], bounds[2], bounds[3]),
        })
    }
    fn instance(
        &self,
        uv: [f32; 4],
        original_image_uv: [f32; 4],
        tint: Color,
        clip_id: u32,
        sampling: ImageSampling,
    ) -> crate::record::instancing::TextureInstance {
        let base = crate::record::instancing::TextureInstance::with_uv(self.bounds, uv, tint)
            .with_quad(self.origin, self.x, self.y)
            .with_original_image_uv(original_image_uv)
            .with_clip_id(clip_id);
        let read = match sampling.read {
            TexelRead::Nearest => base.with_nearest_straight_source(),
            TexelRead::Bilinear => base.with_linear_straight_source(),
            TexelRead::Hardware { levels } => base.with_hardware_straight_source(levels),
        };
        if sampling.bicubic {
            read.with_bicubic_magnification()
        } else {
            read
        }
    }
}

/// How a draw reads its image's texels.
#[derive(Clone, Copy)]
struct ImageSampling {
    read: TexelRead,
    /// `FilterQuality::High`: where the draw magnifies along both axes, the Mitchell
    /// cubic of level zero replaces `read` (ADR-0457 §1).
    bicubic: bool,
}

/// How a draw that is not magnified at `FilterQuality::High` reads its image's texels.
#[derive(Clone, Copy)]
enum TexelRead {
    /// The nearest texel of level zero.
    Nearest,
    /// Four texels of level zero, premultiplied before they are interpolated.
    Bilinear,
    /// Premultiplied taps through the `levels` the texture has.
    Hardware { levels: u32 },
}

/// A loaded image draw: the texture's key and the placement it was loaded at, the
/// image's UV rectangle within it, how its texels are read, and the tiles of an image
/// larger than the texture side.
struct LoadedImage {
    key: TextureKey,
    generation: Generation,
    atlas: [f32; 4],
    sampling: ImageSampling,
    tiles: Option<TileLayout>,
}

/// What an appended image quad is drawn with: its tint, its clip and the paint's blend
/// mode and filter.
#[derive(Clone, Copy)]
struct ImageInk<'a> {
    tint: Color,
    clip_id: u32,
    state: &'a GpuStateStack,
    mode: BlendMode,
    filter: Option<crate::record::image_source::ImageSourceFilter>,
}

impl LoadedImage {
    /// Appends `src` of `image` drawn over `quad`: one instance for an image of one
    /// texture, and for a tiled image one per tile `src` reaches, over the part of `quad`
    /// cut at the fractions of `src` the tile holds, its UV inside the tile's apron
    /// (ADR-0457 §3). `false` when `src` is not inside the image or the segment refused an
    /// instance.
    fn append(
        &self,
        segment: &mut DrawSegment,
        image: &Image,
        quad: &ImageQuad,
        src: Rect<f64>,
        ink: ImageInk<'_>,
    ) -> bool {
        let ImageInk {
            tint,
            clip_id,
            state,
            mode,
            filter,
        } = ink;
        let texel_src = Rect::from_ltrb(
            src.left().floor(),
            src.top().floor(),
            src.right().ceil(),
            src.bottom().ceil(),
        );
        let Some(layout) = self.tiles else {
            let Some(uv) = source_uv(src, image, self.atlas) else {
                return false;
            };
            let Some(clamp_uv) = source_uv(texel_src, image, self.atlas) else {
                return false;
            };
            return append_image(
                segment,
                (self.key.clone(), self.generation),
                quad.instance(uv, clamp_uv, tint, clip_id, self.sampling),
                state,
                mode,
                filter,
            );
        };
        if source_uv(src, image, self.atlas).is_none() {
            return false;
        }
        let side = f64::from(layout.side);
        let apron = f64::from(TILE_APRON);
        // Saturating float-to-int casts: `src` lies inside the image.
        let first_column = (src.left() / side).floor() as u32;
        let last_column = ((src.right() / side).ceil() as u32).min(layout.columns);
        let first_row = (src.top() / side).floor() as u32;
        let last_row = ((src.bottom() / side).ceil() as u32).min(layout.rows);
        for row in first_row..last_row {
            for column in first_column..last_column {
                let [x0, y0, x1, y1] = layout.texels(column, row).map(f64::from);
                let part = Rect::from_ltrb(
                    src.left().max(x0),
                    src.top().max(y0),
                    src.right().min(x1),
                    src.bottom().min(y1),
                );
                if !(part.width() > 0.0 && part.height() > 0.0) {
                    continue;
                }
                let fractions = [
                    (part.left() - src.left()) / src.width(),
                    (part.top() - src.top()) / src.height(),
                    (part.right() - src.left()) / src.width(),
                    (part.bottom() - src.top()) / src.height(),
                ];
                let Some(piece) = quad.part(fractions) else {
                    return false;
                };
                let texture_width = x1 - x0 + 2.0 * apron;
                let texture_height = y1 - y0 + 2.0 * apron;
                let uv = [
                    ((part.left() - x0 + apron) / texture_width) as f32,
                    ((part.top() - y0 + apron) / texture_height) as f32,
                    ((part.right() - x0 + apron) / texture_width) as f32,
                    ((part.bottom() - y0 + apron) / texture_height) as f32,
                ];
                let clamp_uv = [
                    (((texel_src.left() - x0 + apron) / texture_width).clamp(0.0, 1.0)) as f32,
                    (((texel_src.top() - y0 + apron) / texture_height).clamp(0.0, 1.0)) as f32,
                    (((texel_src.right() - x0 + apron) / texture_width).clamp(0.0, 1.0)) as f32,
                    (((texel_src.bottom() - y0 + apron) / texture_height).clamp(0.0, 1.0)) as f32,
                ];
                if !append_image(
                    segment,
                    (
                        self.key.with_tile(layout.index(column, row)),
                        self.generation,
                    ),
                    piece.instance(uv, clamp_uv, tint, clip_id, self.sampling),
                    state,
                    mode,
                    filter,
                ) {
                    return false;
                }
            }
        }
        true
    }
}

/// Loads `image` for a draw with `paint`. `FilterQuality::Medium` and `High` load the
/// image's mip chain, which the cache generates on the first such draw and keeps; `Low`
/// and `None` load a decoded image's one level, so an image never drawn above `Low` pays for
/// no chain. A `KTX2` image keeps its own levels at every quality, and the sampling below
/// decides whether they are read.
///
/// `None` draws nothing: an image the device cannot hold is logged as `what`
/// at each draw, and a `KTX2` image the cache refused was warned once, when
/// the cache stored the refusal.
fn load_image(
    segment: &mut DrawSegment,
    (cache, ledger): (
        &mut TextureCache,
        &mut crate::resources::memory::MemoryLedger,
    ),
    image: &Image,
    paint: Option<&Paint>,
    what: &str,
) -> Option<LoadedImage> {
    let quality = paint.map_or(FilterQuality::Low, |paint| paint.filter_quality);
    // A tiled image's tiles carry one level each.
    let tiled = cache.needs_tiles(image);
    let mip_chain = !tiled && matches!(quality, FilterQuality::Medium | FilterQuality::High);
    let loaded = if tiled {
        cache.load_tiled_image_admitted(image, ledger)
    } else {
        cache.load_image_admitted(image, mip_chain, ledger)
    };
    let cached = match loaded {
        Ok(cached) => cached,
        Err(TextureLoadError::Refused(_)) => return None,
        Err(TextureLoadError::HardLimit {
            resource,
            requested,
            limit,
        }) => {
            segment.record_limit(resource, requested, limit);
            return None;
        }
        Err(error) => {
            tracing::error!(
                event = "image_load_failed",
                "Failed to load {what}: {error}"
            );
            return None;
        }
    };
    // A `KTX2` image carries its own levels whatever the quality, so `Low`
    // reads level zero through the bilinear taps rather than the trilinear
    // sampler, as a decoded image's one level is read.
    let read = match quality {
        FilterQuality::None => TexelRead::Nearest,
        FilterQuality::Medium | FilterQuality::High if cached.hardware_sampled => {
            TexelRead::Hardware {
                levels: cached.mip_count,
            }
        }
        _ => TexelRead::Bilinear,
    };
    Some(LoadedImage {
        key: TextureKey::with_options(image, mip_chain),
        generation: cached.generation,
        atlas: cached.uv_rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
        sampling: ImageSampling {
            read,
            bicubic: quality == FilterQuality::High,
        },
        tiles: cached.tiles.as_ref().map(|grid| grid.layout()),
    })
}
fn valid_affine(matrix: Matrix4) -> bool {
    matrix.m.into_iter().all(f64::is_finite)
        && matrix.m[3] == 0.0
        && matrix.m[7] == 0.0
        && matrix.m[11] == 0.0
        && matrix.m[15] == 1.0
}
fn valid_rect(rect: Rect<f64>) -> bool {
    [
        rect.left(),
        rect.top(),
        rect.right(),
        rect.bottom(),
        rect.width(),
        rect.height(),
    ]
    .into_iter()
    .all(f64::is_finite)
        && rect.width() > 0.0
        && rect.height() > 0.0
}
#[cfg(all(test, feature = "testing"))]
fn full_source(image: &Image) -> Rect<f64> {
    Rect::from_xywh(
        0.0,
        0.0,
        f64::from(image.width()),
        f64::from(image.height()),
    )
}
fn union(bounds: &mut Option<Rect<f64>>, next: Rect<f64>) {
    *bounds = Some(bounds.map_or(next, |old| {
        Rect::from_ltrb(
            old.left().min(next.left()),
            old.top().min(next.top()),
            old.right().max(next.right()),
            old.bottom().max(next.bottom()),
        )
    }));
}
fn source_uv(src: Rect<f64>, image: &Image, atlas: [f32; 4]) -> Option<[f32; 4]> {
    if !valid_rect(src)
        || src.left() < 0.0
        || src.top() < 0.0
        || src.right() > f64::from(image.width())
        || src.bottom() > f64::from(image.height())
    {
        return None;
    }
    let [u0, v0, u1, v1] = atlas;
    Some([
        u0 + (src.left() / f64::from(image.width())) as f32 * (u1 - u0),
        v0 + (src.top() / f64::from(image.height())) as f32 * (v1 - v0),
        u0 + (src.right() / f64::from(image.width())) as f32 * (u1 - u0),
        v0 + (src.bottom() / f64::from(image.height())) as f32 * (v1 - v0),
    ])
}
fn append_image(
    segment: &mut DrawSegment,
    (key, generation): (TextureKey, Generation),
    instance: crate::record::instancing::TextureInstance,
    state: &GpuStateStack,
    mode: BlendMode,
    filter: Option<crate::record::image_source::ImageSourceFilter>,
) -> bool {
    segment.cached_images.push(
        &mut segment.budget,
        CachedImageDraw {
            key,
            generation,
            instance,
            scissor: state.current_scissor(),
            mode: if mode.is_advanced() {
                BlendMode::SrcOver
            } else {
                mode
            },
            filter,
        },
    );
    segment.record_run(
        DrawRun::CachedImage(
            segment.cached_images.len().saturating_sub(1)..segment.cached_images.len(),
        ),
        state.clip_chain_ref(),
    );
    segment.recording_result().is_ok()
}
/// Places `content`, a sibling [`DrawSegment::try_record_sibling`] kept, after
/// everything the open segment of `target` recorded so far.
fn publish(
    target: &mut RecordTarget<'_>,
    content: DrawSegment,
    device_bounds: Rect<f64>,
    mode: BlendMode,
) {
    target.seal();
    if mode.is_advanced() {
        target.order.push(DrawItem::AdvancedShape(AdvancedShapeOp {
            segment: content.seal(),
            mode,
            device_bounds,
            stage: None,
        }));
    } else {
        target.order.push(DrawItem::Segment(content.seal()));
    }
}

impl DrawBatcher {
    #[expect(
        clippy::too_many_arguments,
        reason = "Image recording borrows disjoint frame resources and a complete region operation"
    )]
    pub(crate) fn draw_image_region(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        cache: (
            &mut TextureCache,
            &mut crate::resources::memory::MemoryLedger,
        ),
        image: &Image,
        src: Rect<f64>,
        dst: Rect<f64>,
        tile: Option<Rect<f64>>,
        repeat: ImageRepeat,
        filter: Option<ColorFilter>,
        paint: Option<&Paint>,
    ) {
        if target.segment.recording_result().is_err() {
            return;
        }
        let matrix = state.current_transform_matrix();
        // Validate the region before uploading or admitting any prefix.
        if source_uv(src, image, [0.0, 0.0, 1.0, 1.0]).is_none()
            || !valid_affine(matrix)
            || !valid_rect(dst)
        {
            return;
        }
        let filter = match filter {
            Some(filter) => {
                let Some(filter) =
                    crate::record::image_source::ImageSourceFilter::from_filter(filter)
                else {
                    return;
                };
                Some(filter)
            }
            None => None,
        };
        let mode = paint.map_or(BlendMode::SrcOver, |paint| paint.blend_mode);
        let tint = paint.map_or(Color::WHITE, |paint| paint.color);
        let Some(loaded) = load_image(target.segment, cache, image, paint, "image texture") else {
            return;
        };
        let atlas = loaded.atlas;
        if !mode.is_advanced() {
            if repeat == ImageRepeat::NoRepeat {
                let Some(quad) = ImageQuad::try_new(matrix, dst, state.fit_edges(dst)) else {
                    return;
                };
                if source_uv(src, image, atlas).is_none() {
                    return;
                }
                // The quads of a tiled image are one draw: a refused one takes back
                // the ones before it. Keep compatible consecutive images in the current
                // segment's texture batch.
                if state.has_sdf_clip()
                    && !target.segment.clip_table.can_intern(state.active_clip())
                {
                    target.seal();
                }
                let checkpoint = target.segment.checkpoint_cached_images();
                let clip_id = Self::intern_state_clip(target, state);
                let ink = ImageInk {
                    tint,
                    clip_id,
                    state,
                    mode,
                    filter,
                };
                if !loaded.append(target.segment, image, &quad, src, ink) {
                    target.segment.restore_cached_images(checkpoint);
                }
                return;
            }

            let fitted = tile.unwrap_or_else(|| {
                Rect::from_xywh(dst.left(), dst.top(), src.width(), src.height())
            });
            if !valid_rect(fitted) {
                return;
            }
            let Some(columns) = TileAxis::try_new(
                dst.left(),
                dst.right(),
                fitted.left(),
                fitted.width(),
                repeat != ImageRepeat::RepeatY,
            ) else {
                return;
            };
            let Some(rows) = TileAxis::try_new(
                dst.top(),
                dst.bottom(),
                fitted.top(),
                fitted.height(),
                repeat != ImageRepeat::RepeatX,
            ) else {
                return;
            };

            let mut checkpoint = None;
            let mut resolved_clip_id: Option<u32> = None;

            for row in rows {
                let Ok((top, bottom)) = row else {
                    if let Some(cp) = checkpoint {
                        target.segment.restore_cached_images(cp);
                    }
                    return;
                };
                for column in columns.clone() {
                    let Ok((left, right)) = column else {
                        if let Some(cp) = checkpoint {
                            target.segment.restore_cached_images(cp);
                        }
                        return;
                    };
                    let unclipped = Rect::from_ltrb(left, top, right, bottom);
                    let clipped = Rect::from_ltrb(
                        left.max(dst.left()),
                        top.max(dst.top()),
                        right.min(dst.right()),
                        bottom.min(dst.bottom()),
                    );
                    if !valid_rect(clipped) {
                        continue;
                    }
                    let is_boundary_sliver = clipped.left() > left
                        || clipped.top() > top
                        || clipped.right() < right
                        || clipped.bottom() < bottom;
                    let Some(quad) = ImageQuad::try_new(matrix, clipped, state.fit_edges(clipped))
                    else {
                        if is_boundary_sliver
                            && ImageQuad::try_new(matrix, unclipped, state.fit_edges(unclipped))
                                .is_some()
                        {
                            continue;
                        }
                        if let Some(cp) = checkpoint {
                            target.segment.restore_cached_images(cp);
                        }
                        return;
                    };
                    let map_x = |value: f64| {
                        (src.left() + (value - left) / fitted.width() * src.width())
                            .clamp(src.left(), src.right())
                    };
                    let map_y = |value: f64| {
                        (src.top() + (value - top) / fitted.height() * src.height())
                            .clamp(src.top(), src.bottom())
                    };
                    let tile_src = Rect::from_ltrb(
                        map_x(clipped.left()),
                        map_y(clipped.top()),
                        map_x(clipped.right()),
                        map_y(clipped.bottom()),
                    );
                    if source_uv(tile_src, image, atlas).is_none() {
                        if is_boundary_sliver && source_uv(src, image, atlas).is_some() {
                            continue;
                        }
                        if let Some(cp) = checkpoint {
                            target.segment.restore_cached_images(cp);
                        }
                        return;
                    }
                    let clip_id = if let Some(id) = resolved_clip_id {
                        id
                    } else {
                        // If `active_clip` would overflow the open segment's clip table, seal
                        // the open segment BEFORE taking `checkpoint` so every tile and any
                        // subsequent rollback operate on the exact same `DrawSegment`.
                        if state.has_sdf_clip()
                            && !target.segment.clip_table.can_intern(state.active_clip())
                        {
                            target.seal();
                        }
                        checkpoint = Some(target.segment.checkpoint_cached_images());
                        let id = Self::intern_state_clip(target, state);
                        resolved_clip_id = Some(id);
                        id
                    };
                    let ink = ImageInk {
                        tint,
                        clip_id,
                        state,
                        mode,
                        filter,
                    };
                    if !loaded.append(target.segment, image, &quad, tile_src, ink) {
                        if let Some(cp) = checkpoint {
                            target.segment.restore_cached_images(cp);
                        }
                        return;
                    }
                }
            }
            return;
        }
        let recorded = target.segment.try_record_sibling(|content| {
            let ink = ImageInk {
                tint,
                clip_id: content.clip_table.intern(state.active_clip()).unwrap_or(0),
                state,
                mode,
                filter,
            };
            let mut bounds = None;
            if repeat == ImageRepeat::NoRepeat {
                let quad = ImageQuad::try_new(matrix, dst, state.fit_edges(dst))?;
                if !loaded.append(content, image, &quad, src, ink) {
                    return None;
                }
                union(&mut bounds, quad.bounds);
            } else {
                let fitted = tile.unwrap_or_else(|| {
                    Rect::from_xywh(dst.left(), dst.top(), src.width(), src.height())
                });
                if !valid_rect(fitted) {
                    return None;
                }
                let columns = TileAxis::try_new(
                    dst.left(),
                    dst.right(),
                    fitted.left(),
                    fitted.width(),
                    repeat != ImageRepeat::RepeatY,
                )?;
                let rows = TileAxis::try_new(
                    dst.top(),
                    dst.bottom(),
                    fitted.top(),
                    fitted.height(),
                    repeat != ImageRepeat::RepeatX,
                )?;
                for row in rows {
                    let Ok((top, bottom)) = row else {
                        return None;
                    };
                    for column in columns.clone() {
                        let Ok((left, right)) = column else {
                            return None;
                        };
                        let unclipped = Rect::from_ltrb(left, top, right, bottom);
                        let clipped = Rect::from_ltrb(
                            left.max(dst.left()),
                            top.max(dst.top()),
                            right.min(dst.right()),
                            bottom.min(dst.bottom()),
                        );
                        if !valid_rect(clipped) {
                            continue;
                        }
                        let is_boundary_sliver = clipped.left() > left
                            || clipped.top() > top
                            || clipped.right() < right
                            || clipped.bottom() < bottom;
                        let Some(quad) =
                            ImageQuad::try_new(matrix, clipped, state.fit_edges(clipped))
                        else {
                            if is_boundary_sliver
                                && ImageQuad::try_new(matrix, unclipped, state.fit_edges(unclipped))
                                    .is_some()
                            {
                                continue;
                            }
                            return None;
                        };
                        // First and last tiles retain their natural source phase.
                        let map_x = |value: f64| {
                            (src.left() + (value - left) / fitted.width() * src.width())
                                .clamp(src.left(), src.right())
                        };
                        let map_y = |value: f64| {
                            (src.top() + (value - top) / fitted.height() * src.height())
                                .clamp(src.top(), src.bottom())
                        };
                        let tile_src = Rect::from_ltrb(
                            map_x(clipped.left()),
                            map_y(clipped.top()),
                            map_x(clipped.right()),
                            map_y(clipped.bottom()),
                        );
                        if source_uv(tile_src, image, atlas).is_none() {
                            if is_boundary_sliver && source_uv(src, image, atlas).is_some() {
                                continue;
                            }
                            return None;
                        }
                        if !loaded.append(content, image, &quad, tile_src, ink) {
                            return None;
                        }
                        union(&mut bounds, quad.bounds);
                    }
                }
            }
            bounds
        });
        if let Some((content, bounds)) = recorded {
            publish(target, content, bounds, mode);
        }
    }
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_image(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        cache: (
            &mut TextureCache,
            &mut crate::resources::memory::MemoryLedger,
        ),
        image: &Image,
        dst: Rect<f64>,
        mode: BlendMode,
    ) {
        let paint = Paint::fill(Color::WHITE).with_blend_mode(mode);
        Self::draw_image_region(
            target,
            state,
            cache,
            image,
            full_source(image),
            dst,
            None,
            ImageRepeat::NoRepeat,
            None,
            Some(&paint),
        );
    }
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_image_repeat(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        cache: (
            &mut TextureCache,
            &mut crate::resources::memory::MemoryLedger,
        ),
        image: &Image,
        dst: Rect<f64>,
        repeat: ImageRepeat,
        mode: BlendMode,
    ) {
        let paint = Paint::fill(Color::WHITE).with_blend_mode(mode);
        Self::draw_image_region(
            target,
            state,
            cache,
            image,
            full_source(image),
            dst,
            None,
            repeat,
            None,
            Some(&paint),
        );
    }
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn draw_image_filtered(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        cache: (
            &mut TextureCache,
            &mut crate::resources::memory::MemoryLedger,
        ),
        image: &Image,
        dst: Rect<f64>,
        filter: ColorFilter,
        mode: BlendMode,
    ) {
        let paint = Paint::fill(Color::WHITE).with_blend_mode(mode);
        Self::draw_image_region(
            target,
            state,
            cache,
            image,
            full_source(image),
            dst,
            None,
            ImageRepeat::NoRepeat,
            Some(filter),
            Some(&paint),
        );
    }
    pub(crate) fn draw_image_nine_slice_painted(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        cache: (
            &mut TextureCache,
            &mut crate::resources::memory::MemoryLedger,
        ),
        image: &Image,
        centre: Rect<f64>,
        dst: Rect<f64>,
        paint: Option<&Paint>,
    ) {
        if target.segment.recording_result().is_err()
            || !valid_rect(dst)
            || source_uv(centre, image, [0.0, 0.0, 1.0, 1.0]).is_none()
        {
            return;
        }
        let mode = paint.map_or(BlendMode::SrcOver, |p| p.blend_mode);
        let tint = paint.map_or(Color::WHITE, |p| p.color);
        let Some(loaded) = load_image(target.segment, cache, image, paint, "slice texture") else {
            return;
        };
        let xs = [0.0, centre.left(), centre.right(), f64::from(image.width())];
        let ys = [
            0.0,
            centre.top(),
            centre.bottom(),
            f64::from(image.height()),
        ];
        let inner_left = (dst.left() + centre.left()).min(dst.right());
        let inner_top = (dst.top() + centre.top()).min(dst.bottom());
        let dx = [
            dst.left(),
            inner_left,
            (dst.right() - (f64::from(image.width()) - centre.right())).max(inner_left),
            dst.right(),
        ];
        let dy = [
            dst.top(),
            inner_top,
            (dst.bottom() - (f64::from(image.height()) - centre.bottom())).max(inner_top),
            dst.bottom(),
        ];

        // Validate all 9 slice quads on the stack first so a standard `SrcOver`
        // 9-patch appends directly into the open segment without splitting the render pass;
        // invalid slice geometry returns before mutating the open segment, while budget
        // exhaustion latches `RecordingBudget` to abort the frame cleanly.
        let mut validated: [Option<(ImageQuad, Rect<f64>)>; 9] = std::array::from_fn(|_| None);
        let mut count = 0usize;
        for row in 0..3 {
            for col in 0..3 {
                let tile = Rect::from_ltrb(dx[col], dy[row], dx[col + 1], dy[row + 1]);
                let src = Rect::from_ltrb(xs[col], ys[row], xs[col + 1], ys[row + 1]);
                if !valid_rect(tile) || !valid_rect(src) {
                    continue;
                }
                let Some(quad) = ImageQuad::try_new(
                    state.current_transform_matrix(),
                    tile,
                    state.fit_edges(tile),
                ) else {
                    return;
                };
                if source_uv(src, image, loaded.atlas).is_none() {
                    return;
                }
                validated[count] = Some((quad, src));
                count += 1;
            }
        }
        if count == 0 {
            return;
        }
        if !mode.is_advanced() {
            let ink = ImageInk {
                tint,
                clip_id: Self::intern_state_clip(target, state),
                state,
                mode,
                filter: None,
            };
            for (quad, src) in validated[..count].iter().flatten() {
                if !loaded.append(target.segment, image, quad, *src, ink) {
                    return;
                }
            }
            return;
        }

        let recorded = target.segment.try_record_sibling(|content| {
            let ink = ImageInk {
                tint,
                clip_id: content.clip_table.intern(state.active_clip()).unwrap_or(0),
                state,
                mode,
                filter: None,
            };
            let mut bounds = None;
            for (quad, src) in validated[..count].iter().flatten() {
                if !loaded.append(content, image, quad, *src, ink) {
                    return None;
                }
                union(&mut bounds, quad.bounds);
            }
            bounds
        });
        if let Some((content, bounds)) = recorded {
            publish(target, content, bounds, mode);
        }
    }
    /// Records the sprites of `image` at their `transforms`, each sprite's
    /// colour combined with its image by `color_blend` (the image is the
    /// source, the colour the destination, as a mesh's `VertexBlendMode`
    /// takes them, ADR-0457 §2), and the result composited by the paint's
    /// blend mode.
    ///
    /// Every mode takes the same quad route (`LoadedImage::append`, tiled
    /// images included): without colours, and under `Src`, a sprite is its
    /// image; under `Modulate` its image tinted by its colour; every other mode
    /// combines the interpolated sample with the sprite's colour through
    /// `ImageSourceFilter::sprite_blend`, and in every case the paint's colour
    /// tints the result.
    #[expect(
        clippy::too_many_arguments,
        reason = "Sprites share one source cache and complete per-sprite affine transforms"
    )]
    pub(crate) fn draw_atlas_painted(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        cache: (
            &mut TextureCache,
            &mut crate::resources::memory::MemoryLedger,
        ),
        image: &Image,
        sprites: &[Rect<f64>],
        transforms: &[Matrix4],
        colors: Option<&[Color]>,
        color_blend: BlendMode,
        paint: Option<&Paint>,
    ) {
        if target.segment.recording_result().is_err()
            || sprites.len() != transforms.len()
            || colors.is_some_and(|c| c.len() != sprites.len())
            || sprites.is_empty()
        {
            return;
        }
        let mode = paint.map_or(BlendMode::SrcOver, |paint| paint.blend_mode);
        let Some(loaded) = load_image(target.segment, cache, image, paint, "atlas image") else {
            return;
        };
        let atlas = loaded.atlas;
        // Validate all sprite quads and source rectangles before mutating the
        // open segment so an invalid trailing sprite drops the whole
        // `draw_atlas` op atomically without poisoning the frame.
        for (src, transform) in sprites.iter().zip(transforms) {
            let matrix = state.current_transform_matrix() * *transform;
            if ImageQuad::try_new(
                matrix,
                Rect::from_xywh(0.0, 0.0, src.width(), src.height()),
                SPRITE,
            )
            .is_none()
                || source_uv(*src, image, atlas).is_none()
            {
                return;
            }
        }
        let sprite_ink = |index: usize, clip_id: u32| -> ImageInk<'_> {
            match (colors, color_blend) {
                (None, _) | (Some(_), BlendMode::Src) => ImageInk {
                    tint: paint.map_or(Color::WHITE, |p| p.color),
                    clip_id,
                    state,
                    mode,
                    filter: None,
                },
                (Some(colors), BlendMode::Modulate) => {
                    let tint = colors.get(index).copied().unwrap_or(Color::WHITE);
                    ImageInk {
                        tint: paint.map_or(tint, |p| tint.multiply(p.color)),
                        clip_id,
                        state,
                        mode,
                        filter: None,
                    }
                }
                (Some(colors), blend) => {
                    let color = colors.get(index).copied().unwrap_or(Color::WHITE);
                    let tint = paint.map_or(Color::WHITE, |p| p.color);
                    ImageInk {
                        tint,
                        clip_id,
                        state,
                        mode,
                        filter: Some(
                            crate::record::image_source::ImageSourceFilter::sprite_blend(
                                color, blend,
                            ),
                        ),
                    }
                }
            }
        };
        if !mode.is_advanced() {
            let clip_id = Self::intern_state_clip(target, state);
            for (index, (src, transform)) in sprites.iter().zip(transforms).enumerate() {
                let matrix = state.current_transform_matrix() * *transform;
                let Some(quad) = ImageQuad::try_new(
                    matrix,
                    Rect::from_xywh(0.0, 0.0, src.width(), src.height()),
                    SPRITE,
                ) else {
                    return;
                };
                if !loaded.append(
                    target.segment,
                    image,
                    &quad,
                    *src,
                    sprite_ink(index, clip_id),
                ) {
                    return;
                }
            }
            return;
        }
        let recorded = target.segment.try_record_sibling(|content| {
            let content_clip_id = content.clip_table.intern(state.active_clip()).unwrap_or(0);
            let mut bounds = None;
            for (index, (src, transform)) in sprites.iter().zip(transforms).enumerate() {
                let matrix = state.current_transform_matrix() * *transform;
                let quad = ImageQuad::try_new(
                    matrix,
                    Rect::from_xywh(0.0, 0.0, src.width(), src.height()),
                    SPRITE,
                )?;
                let ink = sprite_ink(index, content_clip_id);
                if !loaded.append(content, image, &quad, *src, ink) {
                    return None;
                }
                union(&mut bounds, quad.bounds);
            }
            bounds
        });
        if let Some((content, bounds)) = recorded {
            publish(target, content, bounds, mode);
        }
    }
    /// Record an already resolved allocation and effective sampling policy.
    pub(crate) fn draw_texture(
        target: &mut RecordTarget<'_>,
        state: &GpuStateStack,
        lease: crate::resources::external_textures::ExternalAllocationLease,
        sampling: crate::resources::external_textures::ExternalSampling,
        placement: ExternalTexturePlacement,
    ) {
        let ExternalTexturePlacement { dst, src, opacity } = placement;
        if target.segment.recording_result().is_err() {
            return;
        }
        let (width, height) = lease.size();
        let src_uv = src.map_or([0.0, 0.0, 1.0, 1.0], |rect| {
            [
                rect.left() / f64::from(width),
                rect.top() / f64::from(height),
                rect.right() / f64::from(width),
                rect.bottom() / f64::from(height),
            ]
        });
        let tint = match lease.descriptor().alpha {
            crate::resources::external_textures::ExternalAlpha::Premultiplied => [opacity; 4],
            _ => [1.0, 1.0, 1.0, opacity],
        };
        let Some(quad) =
            ImageQuad::try_new(state.current_transform_matrix(), dst, state.fit_edges(dst))
        else {
            target
                .segment
                .record_external_error(crate::error::ExternalTextureError::InvalidDestination);
            return;
        };
        let clamp_uv = src.map_or([0.0, 0.0, 1.0, 1.0], |rect| {
            [
                (rect.left().floor() / f64::from(width)) as f32,
                (rect.top().floor() / f64::from(height)) as f32,
                (rect.right().ceil() / f64::from(width)) as f32,
                (rect.bottom().ceil() / f64::from(height)) as f32,
            ]
        });
        let clip_id = Self::intern_state_clip(target, state);
        let instance = crate::record::instancing::TextureInstance::with_uv_tint_f32(
            quad.bounds,
            src_uv.map(|v| v as f32),
            tint,
        )
        .with_quad(quad.origin, quad.x, quad.y)
        .with_original_image_uv(clamp_uv)
        .with_clip_id(clip_id);
        let instance = match (lease.descriptor().alpha, sampling) {
            (crate::resources::external_textures::ExternalAlpha::Opaque, _) => {
                instance.with_opaque_source()
            }
            (
                crate::resources::external_textures::ExternalAlpha::Straight,
                crate::resources::external_textures::ExternalSampling::Linear,
            ) => instance.with_linear_straight_source(),
            _ => instance,
        };
        target.segment.external_images.push(
            &mut target.segment.budget,
            (lease, instance, state.current_scissor(), sampling),
        );
        target.segment.record_run(
            DrawRun::ExternalImage(
                target.segment.external_images.len().saturating_sub(1)
                    ..target.segment.external_images.len(),
            ),
            state.clip_chain_ref(),
        );
    }
}
