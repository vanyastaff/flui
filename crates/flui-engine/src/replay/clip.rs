//! Immutable per-target clip bindings; mask coordinates belong to the attachment.
//!
//! A mask is read only by fragments that pass their draw's hardware scissor
//! (`finalClipCoverage` reads zero outside the mask's extent). So a mask is
//! resolved over its clip's root bounds mapped into the attachment, cut to the
//! footprint of the draws that read it: the bounding box of their scissors,
//! clamped to the attachment. A partial frame's damage and a clip's enclosing
//! rectangle are such scissors, so neither pays for pixels no draw writes.
use super::{GpuReplay, ReplayContext};
use crate::{
    device::domain::PreparedCost,
    error::Result,
    pixel_space::AttachmentOrigin,
    record::command_ir::{DrawRun, DrawSegment, ScissorRect},
    record::{clip_chain::ClipChain, clip_contour::ClipContours},
    replay::clip_mask::{
        kept::{FoundMask, KeptMasks, MaskKey},
        sheet::{MaskSheets, SheetMask},
        tiles::MaskTiles,
    },
    replay::pipeline_set::PipelineSet,
    resources::{GpuResources, small_lru::SmallLru, texture_pool::PooledTexture},
};
use flui_foundation::geometry::Rect;
use smallvec::SmallVec;

/// Group 0, binding 0, of every quad pipeline: the `Viewport` block of the
/// shaders, `[width, height, origin x, origin y, headroom, 0, 0, 0]`. A shader
/// that reads no headroom declares the first 16 bytes; the vertex stages of
/// `texture_instanced.wgsl` and `image_shader.wgsl` read the headroom and hand it
/// to their fragment stage as a flat varying, since the uniform is bound to the
/// vertex stage alone (ADR-0477 §2).
pub(super) fn viewport_uniform(
    (width, height): (u32, u32),
    origin: AttachmentOrigin,
    headroom: f32,
) -> [f32; 8] {
    [
        width as f32,
        height as f32,
        origin.x as f32,
        origin.y as f32,
        headroom,
        0.0,
        0.0,
        0.0,
    ]
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ClipBindingKey {
    // Strong clip identity prevents allocation-pointer ABA during replay.
    clip: ClipChain,
    attachment_size: (u32, u32),
    uniform_size: (u32, u32),
    origin: AttachmentOrigin,
}

/// Where a draw reads its mask: the uniform of `shaders/include/clip_mask_read.wgsl`. Zero for no mask.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct MaskPlace {
    /// The attachment pixel of the mask's first.
    origin: [i32; 2],
    is_enabled: i32,
    _pad: i32,
    /// Its first texel in the texture.
    at: [u32; 2],
    extent: [u32; 2],
}

impl MaskPlace {
    /// A mask of `extent` pixels from the attachment pixel `origin`, both within an attachment, no wider
    /// than `i32`, that lies in its texture from `at` on.
    fn of(origin: (u32, u32), at: [u32; 2], extent: (u32, u32)) -> Self {
        Self {
            origin: [origin.0 as i32, origin.1 as i32],
            is_enabled: 1,
            at,
            extent: extent.into(),
            ..Self::default()
        }
    }
}

/// Target clip-binding caches, the scratch masks are worked out with, and pooled
/// per-frame mask textures owned by [`super::GpuReplay`].
pub(crate) struct ClipReplayState {
    dummy_mask_view: wgpu::TextureView,
    disabled_clip_buffer: wgpu::Buffer,
    /// Keyed by the uniform size, the attachment origin and the bits of the
    /// output headroom: every input of [`viewport_uniform`].
    /// A pass takes one for its target and one for each rect it is bounded to.
    unclipped_bindings: SmallLru<((u32, u32), AttachmentOrigin, u32), wgpu::BindGroup, 32>,
    // Every cached mask is drawn earlier in the same submit encoder. One
    // clip can hold masks over different crops, and crops its interior holds
    // whole; a request reuses any whose crop contains its own and answers it
    // (`CropBinding::answers`).
    bindings: rustc_hash::FxHashMap<ClipBindingKey, Vec<(MaskCrop, CropBinding)>>,
    contours: ClipContours,
    tiles: MaskTiles,
    /// The masks that were asked for and are not drawn yet.
    sheets: MaskSheets,
    /// What was asked for of each of them, by its number there.
    asks: Vec<(ClipBindingKey, MaskCrop, u32)>,
    /// The masks a later draw may find again.
    pub(crate) kept: KeptMasks,
    pub(super) segment_bindings: Vec<wgpu::BindGroup>,
    /// The per-run bindings of the rect-sized pass being replayed.
    pub(super) rect_bindings: Vec<wgpu::BindGroup>,
    pub(super) segment_uses: rustc_hash::FxHashMap<ClipChain, super::flush::ordered::ClipUse>,
    /// The masks that go back to the pool with the frame.
    frame_masks: Vec<PooledTexture>,
}

/// Where the coverage of a mask is.
enum MaskWork {
    /// In the texture of an earlier draw.
    Kept(FoundMask),
    /// Among the masks that wait to be drawn, by this number.
    Waits(u32),
    /// In the tiles just cut, to be drawn and kept under this key.
    Cut(MaskKey),
}

/// The binding a clip is read through.
#[derive(Clone, Debug)]
pub(crate) enum ClipBinding {
    Ready(wgpu::BindGroup),
    /// Its mask is drawn by [`GpuReplay::draw_clip_masks`], which answers the binding under this number.
    Waits(usize),
}

impl ClipBinding {
    /// The binding, where the masks asked for were `drawn`.
    pub(crate) fn drawn(self, drawn: &[wgpu::BindGroup]) -> wgpu::BindGroup {
        match self {
            Self::Ready(binding) => binding,
            Self::Waits(ask) => drawn[ask].clone(),
        }
    }
}

impl ClipReplayState {
    pub(super) fn new(
        device: &wgpu::Device,
        viewport_layout: &wgpu::BindGroupLayout,
        initial_width: u32,
        initial_height: u32,
    ) -> (Self, wgpu::BindGroup) {
        use wgpu::util::DeviceExt as _;

        let viewport_data =
            viewport_uniform((initial_width, initial_height), AttachmentOrigin::ROOT, 1.0);
        let viewport_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Viewport Uniform Buffer"),
            contents: bytemuck::cast_slice(&viewport_data),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let dummy_mask_view = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Disabled clip placeholder"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::R8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let disabled_clip_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("Disabled clip consumer"),
            contents: bytemuck::bytes_of(&MaskPlace::default()),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let viewport_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Viewport Bind Group"),
            layout: viewport_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: viewport_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&dummy_mask_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: disabled_clip_buffer.as_entire_binding(),
                },
            ],
        });

        (
            Self {
                dummy_mask_view,
                disabled_clip_buffer,
                unclipped_bindings: SmallLru::new(),
                bindings: rustc_hash::FxHashMap::default(),
                contours: ClipContours::default(),
                tiles: MaskTiles::default(),
                sheets: MaskSheets::default(),
                asks: Vec::new(),
                kept: KeptMasks::default(),
                segment_bindings: Vec::new(),
                rect_bindings: Vec::new(),
                segment_uses: rustc_hash::FxHashMap::default(),
                frame_masks: Vec::new(),
            },
            viewport_bind_group,
        )
    }

    pub(super) fn begin_submit(&mut self) {
        self.bindings.clear();
        self.start_masks();
        self.kept.begin_replay();
    }

    /// Forgets what was asked for by a pass that failed before its masks were drawn.
    pub(super) fn start_masks(&mut self) {
        self.sheets.clear();
        self.asks.clear();
    }

    /// Holds what `key` resolved to over `crop`.
    fn hold(&mut self, key: ClipBindingKey, crop: MaskCrop, binding: CropBinding) {
        self.bindings.entry(key).or_default().push((crop, binding));
    }

    pub(super) fn finish_frame(&mut self) {
        self.start_masks();
        self.bindings.clear();
        self.frame_masks.clear();
        self.kept.end_frame();
    }

    pub(super) fn reclaim(&mut self) {
        self.frame_masks.clear();
        self.kept.end_frame();
        self.bindings.clear();
        self.bindings.shrink_to_fit();
        self.segment_bindings.clear();
        self.segment_bindings.shrink_to_fit();
        self.rect_bindings.clear();
        self.rect_bindings.shrink_to_fit();
        self.segment_uses.clear();
        self.segment_uses.shrink_to_fit();
        self.frame_masks.shrink_to_fit();
        self.unclipped_bindings.clear();
        self.contours = ClipContours::default();
        self.tiles = MaskTiles::default();
        self.sheets = MaskSheets::default();
        self.asks = Vec::new();
    }

    /// The mask of `extent` pixels that `clip` leaves from the root pixel `first`
    /// on: one kept from an earlier draw, or else the tiles to draw it with, in
    /// [`Self::tiles`].
    fn work_out(
        &mut self,
        clip: &ClipChain,
        first: glam::DVec2,
        extent: (u32, u32),
        resources: &mut GpuResources,
    ) -> Result<MaskWork> {
        let most = resources.clip_work_left();
        let mask = clip
            .contours_into(first, extent, most, &mut self.contours)
            .and_then(|()| {
                let key = MaskKey::of(&self.contours);
                if let Some(mask) = self.kept.find(key, &self.contours) {
                    return Ok((MaskWork::Kept(mask), self.contours.work()));
                }
                if let Some(waits) = self.sheets.find(key, &self.contours) {
                    return Ok((MaskWork::Waits(waits), self.contours.work()));
                }
                self.tiles.resolve(&self.contours, extent, most)?;
                Ok((MaskWork::Cut(key), self.tiles.work()))
            });
        match mask {
            Ok((mask, work)) => {
                resources.charge_clip_work(work);
                Ok(mask)
            }
            Err(refused) => {
                // What was asked for on the way to the limit is no measure of a frame.
                self.contours = ClipContours::default();
                self.tiles = MaskTiles::default();
                self.sheets = MaskSheets::default();
                self.asks = Vec::new();
                Err(refused)
            }
        }
    }

    #[cfg(all(test, feature = "testing"))]
    pub(super) fn hold_mask(&mut self, mask: PooledTexture) {
        self.frame_masks.push(mask);
    }

    #[cfg(all(test, feature = "testing"))]
    pub(super) fn retained_scratch_capacity(&self) -> usize {
        self.bindings.capacity()
            + self.segment_bindings.capacity()
            + self.rect_bindings.capacity()
            + self.segment_uses.capacity()
            + self.contours.capacity()
            + self.tiles.capacity()
            + self.sheets.capacity()
            + self.asks.capacity()
    }
}

/// The attachment pixels, `left..right` by `top..bottom`, that the draws
/// reading one clip mask can write: the bounding box of their scissors,
/// clamped to the attachment. Never empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MaskFootprint {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl MaskFootprint {
    /// The pixels a draw under `scissor` can write in an `attachment` whose
    /// pixel (0, 0) is root pixel `origin`, clamped exactly as replay clamps
    /// it; `None` when the draw is skipped. A `None` scissor is the whole
    /// attachment.
    pub(crate) fn from_scissor(
        scissor: ScissorRect,
        attachment: (u32, u32),
        origin: AttachmentOrigin,
    ) -> Option<Self> {
        let rect = super::flush::scissor_texels(scissor, attachment, origin)?;
        Some(Self {
            left: rect.x(),
            top: rect.y(),
            right: rect.right(),
            bottom: rect.bottom(),
        })
    }

    /// The pixels every piece of `run` that replay draws can write.
    pub(crate) fn from_run(
        segment: &DrawSegment,
        run: &DrawRun,
        attachment: (u32, u32),
        origin: AttachmentOrigin,
    ) -> Option<Self> {
        let mut footprint = None;
        segment.visit_scissors(run, &mut |_, scissor| {
            footprint = Self::union(footprint, Self::from_scissor(scissor, attachment, origin));
        });
        footprint
    }

    /// The bounding box of both footprints.
    pub(crate) fn union(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        match (a, b) {
            (Some(a), Some(b)) => Some(Self {
                left: a.left.min(b.left),
                top: a.top.min(b.top),
                right: a.right.max(b.right),
                bottom: a.bottom.max(b.bottom),
            }),
            (a, None) => a,
            (None, b) => b,
        }
    }
}

/// The attachment pixels a clip mask is resolved over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MaskCrop {
    /// No pixel a draw writes lies inside the clip's bounds: a mask of
    /// no pixel, so the draws write nothing (fail closed).
    Empty,
    /// `extent` pixels from attachment pixel `origin`.
    Region {
        origin: (u32, u32),
        extent: (u32, u32),
    },
}

impl MaskCrop {
    /// Whether `self` is every pixel of `footprint`, so no pixel a draw
    /// writes lies outside it, where a mask reads zero.
    pub(crate) fn is_footprint(self, footprint: Option<MaskFootprint>) -> bool {
        let Some(footprint) = footprint else {
            return false;
        };
        self == Self::Region {
            origin: (footprint.left, footprint.top),
            extent: (
                footprint.right - footprint.left,
                footprint.bottom - footprint.top,
            ),
        }
    }

    /// Whether a mask resolved over `self` answers a request for `other`.
    ///
    /// Outside its region a mask reads zero, which is the clip's coverage
    /// only outside the clip's bounds, so a mask serves exactly the requests
    /// whose region it contains.
    pub(crate) fn contains(self, other: Self) -> bool {
        match (self, other) {
            (_, Self::Empty) => true,
            (Self::Empty, Self::Region { .. }) => false,
            (
                Self::Region { origin, extent },
                Self::Region {
                    origin: inner,
                    extent: inner_extent,
                },
            ) => {
                let right = u64::from(origin.0) + u64::from(extent.0);
                let bottom = u64::from(origin.1) + u64::from(extent.1);
                origin.0 <= inner.0
                    && origin.1 <= inner.1
                    && u64::from(inner.0) + u64::from(inner_extent.0) <= right
                    && u64::from(inner.1) + u64::from(inner_extent.1) <= bottom
            }
        }
    }
}

/// The crop a mask is resolved over: `root_bounds` (the clip's root-space
/// bounds; `None` is unbounded) counted from `attachment`, the root pixel the
/// attachment's first one is, rounded out, then cut to `footprint`, which lies
/// inside the attachment. A `None` footprint is a clip no draw reads through,
/// which fails closed.
///
/// Cutting can only shrink the crop: wherever the bounds round out past the
/// footprint (a f64 edge a hair past an integer), the footprint wins.
pub(crate) fn mask_crop(
    root_bounds: Option<Rect<f64>>,
    attachment: AttachmentOrigin,
    footprint: Option<MaskFootprint>,
) -> MaskCrop {
    let Some(footprint) = footprint else {
        return MaskCrop::Empty;
    };
    let mut crop = [
        f64::from(footprint.left),
        f64::from(footprint.top),
        f64::from(footprint.right),
        f64::from(footprint.bottom),
    ];
    if let Some(bounds) = root_bounds {
        if bounds.is_empty() {
            return MaskCrop::Empty;
        }
        let (x, y) = (attachment.x as f64, attachment.y as f64);
        // `max`/`min` keep the footprint's edge where a bound is NaN.
        crop = [
            (bounds.left() - x).floor().max(crop[0]),
            (bounds.top() - y).floor().max(crop[1]),
            (bounds.right() - x).ceil().min(crop[2]),
            (bounds.bottom() - y).ceil().min(crop[3]),
        ];
    }
    if crop[2] <= crop[0] || crop[3] <= crop[1] {
        return MaskCrop::Empty;
    }
    // Every edge lies within the footprint's `u32` pixels.
    MaskCrop::Region {
        origin: (crop[0] as u32, crop[1] as u32),
        extent: ((crop[2] - crop[0]) as u32, (crop[3] - crop[1]) as u32),
    }
}

impl GpuReplay {
    pub(crate) fn prepare_unclipped_binding(
        &mut self,
        device: &wgpu::Device,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
    ) -> Result<wgpu::BindGroup> {
        let key = (
            self.uniform_size,
            self.attachment_origin,
            self.output_headroom.to_bits(),
        );
        let dummy_mask_view = &self.clips.dummy_mask_view;
        let disabled_clip_buffer = &self.clips.disabled_clip_buffer;
        self.clips
            .unclipped_bindings
            .try_get_or_insert_with(
                &key,
                || key,
                || -> Result<wgpu::BindGroup> {
                    resources.reserve_prepared(PreparedCost::objects(2))?;
                    let viewport = viewport_uniform(key.0, key.1, f32::from_bits(key.2));
                    let viewport_buffer = {
                        use wgpu::util::DeviceExt as _;
                        device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                            label: Some("Immutable clip viewport"),
                            contents: bytemuck::cast_slice(&viewport),
                            usage: wgpu::BufferUsages::UNIFORM,
                        })
                    };
                    resources.count_bind_group_creation();
                    Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("Immutable target clip binding"),
                        layout: pipelines.viewport_bind_group_layout(),
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: viewport_buffer.as_entire_binding(),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::TextureView(dummy_mask_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: disabled_clip_buffer.as_entire_binding(),
                            },
                        ],
                    }))
                },
            )
            .cloned()
    }

    pub(super) fn create_target_binding(
        &self,
        device: &wgpu::Device,
        pipelines: &PipelineSet,
        resources: &mut GpuResources,
        mask: &wgpu::TextureView,
        place: MaskPlace,
    ) -> Result<wgpu::BindGroup> {
        resources.reserve_prepared(PreparedCost::objects(3))?;
        let viewport = viewport_uniform(
            self.uniform_size,
            self.attachment_origin,
            self.output_headroom,
        );
        let viewport_slice = resources
            .uniform_pool_mut()
            .alloc(bytemuck::cast_slice(&viewport));
        let consumer_slice = resources
            .uniform_pool_mut()
            .alloc(bytemuck::bytes_of(&place));
        resources.count_bind_group_creation();
        Ok(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Immutable target clip binding"),
            layout: pipelines.viewport_bind_group_layout(),
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: viewport_slice.as_binding_resource(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(mask),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: consumer_slice.as_binding_resource(),
                },
            ],
        }))
    }

    /// The binding through which draws under `clip` read their coverage on an
    /// attachment of `ctx.viewport_size`, resolved over `footprint`, the
    /// attachment pixels those draws can write (see [`MaskFootprint`]).
    pub(crate) fn prepare_clip_binding(
        &mut self,
        clip: &ClipChain,
        footprint: Option<MaskFootprint>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<wgpu::BindGroup> {
        self.clips.start_masks();
        let binding = self.ask_clip_binding(clip, footprint, ctx)?;
        let drawn = self.draw_clip_masks(ctx)?;
        Ok(binding.drawn(&drawn))
    }

    /// The same for one of the clips of a pass. Their masks are drawn together, by
    /// [`Self::draw_clip_masks`], before that pass begins.
    pub(super) fn ask_clip_binding(
        &mut self,
        clip: &ClipChain,
        footprint: Option<MaskFootprint>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<ClipBinding> {
        let ReplayContext {
            viewport_size: attachment_size,
            device,
            pipelines,
            resources,
            ..
        } = ctx.reborrow();
        if clip.is_unclipped() {
            let binding = self.prepare_unclipped_binding(device, pipelines, resources)?;
            return Ok(ClipBinding::Ready(binding));
        }
        // The crop is part of the request: it is known before the cache is
        // consulted, and a cached mask answers only a crop it contains.
        let crop = mask_crop(clip.root_bounds()?, self.attachment_origin, footprint);
        let binding_key = ClipBindingKey {
            clip: clip.clone(),
            attachment_size,
            uniform_size: self.uniform_size,
            origin: self.attachment_origin,
        };
        let held = self
            .clips
            .bindings
            .get(&binding_key)
            .and_then(|crops| held_binding(crops, crop, footprint))
            .cloned();
        match held {
            Some(CropBinding::Mask(binding)) => return Ok(ClipBinding::Ready(binding)),
            Some(CropBinding::Contained) => {
                let binding = self.prepare_unclipped_binding(device, pipelines, resources)?;
                return Ok(ClipBinding::Ready(binding));
            }
            None => {}
        }
        resources.reserve_prepared(PreparedCost::objects(3))?;
        let reserve_failed = |source| crate::error::Error::PreparedResourceAllocation {
            resource: "attachment clip bindings",
            source,
        };
        self.clips.bindings.try_reserve(1).map_err(reserve_failed)?;
        let MaskCrop::Region { origin, extent } = crop else {
            // Read for each pixel, and zero there: a mask of no pixel needs no texture.
            let place = MaskPlace {
                is_enabled: 1,
                ..MaskPlace::default()
            };
            let nothing = self.clips.dummy_mask_view.clone();
            let binding =
                self.create_target_binding(device, pipelines, resources, &nothing, place)?;
            let held = CropBinding::Mask(binding.clone());
            self.clips.hold(binding_key, crop, held);
            return Ok(ClipBinding::Ready(binding));
        };
        let AttachmentOrigin { x, y } = self.attachment_origin;
        let first = glam::dvec2(
            (x + i64::from(origin.0)) as f64,
            (y + i64::from(origin.1)) as f64,
        );
        let mask = self.clips.work_out(clip, first, extent, resources)?;
        let whole = match &mask {
            MaskWork::Kept(mask) => mask.whole,
            MaskWork::Waits(at) => self.clips.sheets.masks()[*at as usize].whole,
            MaskWork::Cut(_) => {
                let pixels = extent.0 as usize * extent.1 as usize;
                self.clips.tiles.cover(pixels)
            }
        };
        // The clip already contains every pixel the draws can write: they draw
        // unclipped and no mask is drawn. The verdict is kept under the key,
        // so a later segment under the same clip works out no mask.
        if contains_its_draws(crop, footprint, whole) {
            self.clips.hold(binding_key, crop, CropBinding::Contained);
            let binding = self.prepare_unclipped_binding(device, pipelines, resources)?;
            return Ok(ClipBinding::Ready(binding));
        }
        let clips = &mut self.clips;
        let waits = match mask {
            MaskWork::Kept(mask) => {
                let place = MaskPlace::of(origin, mask.at, extent);
                let binding =
                    self.create_target_binding(device, pipelines, resources, &mask.view, place)?;
                let held = CropBinding::Mask(binding.clone());
                self.clips.hold(binding_key, crop, held);
                return Ok(ClipBinding::Ready(binding));
            }
            MaskWork::Waits(at) => at,
            MaskWork::Cut(key) => {
                let mask = SheetMask::new(key, clips.contours.clone(), extent, whole);
                clips.sheets.add(mask, &clips.tiles)
            }
        };
        clips.asks.push((binding_key, crop, waits));
        Ok(ClipBinding::Waits(clips.asks.len() - 1))
    }

    /// Draws the masks that [`Self::ask_clip_binding`] found missing, and answers the binding of each ask
    /// that waited for one, in their order.
    pub(super) fn draw_clip_masks(
        &mut self,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Vec<wgpu::BindGroup>> {
        if self.clips.asks.is_empty() {
            return Ok(Vec::new());
        }
        let ReplayContext {
            device,
            pipelines,
            resources,
            encoder,
            ..
        } = ctx.reborrow();
        let limit = device.limits().max_texture_dimension_2d;
        let mut textures = SmallVec::<[PooledTexture; 1]>::new();
        for sheet in 0..self.clips.sheets.lay_out(limit) {
            let (extent, tiles) = self.clips.sheets.sheet(sheet);
            textures.push(pipelines.clip_mask().draw(
                pipelines.frame_device(device),
                resources,
                encoder,
                tiles,
                extent,
            )?);
        }
        let mut asks = std::mem::take(&mut self.clips.asks);
        let mut bindings = Vec::with_capacity(asks.len());
        for (key, crop, mask) in asks.drain(..) {
            let mask = &self.clips.sheets.masks()[mask as usize];
            let MaskCrop::Region { origin, extent } = crop else {
                unreachable!("BUG: a mask of no pixel waits for nothing")
            };
            let place = MaskPlace::of(origin, mask.at, extent);
            let view = textures[mask.sheet as usize].view();
            let binding = self.create_target_binding(device, pipelines, resources, view, place)?;
            let held = CropBinding::Mask(binding.clone());
            self.clips.hold(key, crop, held);
            bindings.push(binding);
        }
        self.clips.asks = asks;
        let clips = &mut self.clips;
        for (sheet, texture) in textures.into_iter().enumerate() {
            let refused = clips.kept.keep(texture, clips.sheets.take(sheet));
            clips.frame_masks.extend(refused);
        }
        clips.sheets.clear();
        Ok(bindings)
    }
}

/// What one clip resolved for one crop of the attachment.
#[derive(Clone, Debug)]
pub(crate) enum CropBinding {
    /// The clip's coverage over the crop.
    Mask(wgpu::BindGroup),
    /// Every pixel of the crop lies in the clip's interior, where coverage is
    /// full, so draws confined to the crop need no mask.
    Contained,
}

impl CropBinding {
    /// Whether this binding, held for a crop that contains `crop`, serves
    /// draws that write `footprint` through `crop`.
    ///
    /// A mask reads the clip's coverage at every pixel of its crop and zero
    /// outside the clip's bounds, so it serves every request. A contained crop
    /// says nothing of the pixels past it, so it serves only draws that write
    /// no pixel outside the requested crop.
    fn answers(&self, crop: MaskCrop, footprint: Option<MaskFootprint>) -> bool {
        match self {
            Self::Mask(_) => true,
            Self::Contained => crop.is_footprint(footprint),
        }
    }
}

/// The binding one clip holds that serves draws writing `footprint` through
/// `crop`: a held crop that contains `crop` and answers the request.
pub(crate) fn held_binding(
    crops: &[(MaskCrop, CropBinding)],
    crop: MaskCrop,
    footprint: Option<MaskFootprint>,
) -> Option<&CropBinding> {
    crops
        .iter()
        .find(|(held, binding)| held.contains(crop) && binding.answers(crop, footprint))
        .map(|(_, binding)| binding)
}

/// Whether the clip contains every pixel its draws can write, so they draw
/// unclipped: `crop` is every pixel of `footprint`, and its mask covers the
/// `whole` of it.
///
/// Both halves are needed. Outside its crop a mask reads zero, so draws that
/// write past the crop are clipped there even where the crop is covered whole.
pub(crate) fn contains_its_draws(
    crop: MaskCrop,
    footprint: Option<MaskFootprint>,
    whole: bool,
) -> bool {
    whole && crop.is_footprint(footprint)
}

#[cfg(test)]
mod tests {
    use super::{
        CropBinding, MaskCrop, MaskFootprint, contains_its_draws, held_binding, mask_crop,
    };
    use crate::pixel_space::{AttachmentOrigin, RootRect};
    use crate::record::{
        budget::RecordingBudget,
        clip_chain::{ClipChain, ClipOp},
        clip_contour::ClipContours,
        clip_geometry::{ValidatedAffine, ValidatedClip},
    };
    use crate::replay::clip_mask::tiles::MaskTiles;
    use flui_foundation::geometry::{RRect, Rect};

    fn region(origin: (u32, u32), extent: (u32, u32)) -> MaskCrop {
        MaskCrop::Region { origin, extent }
    }

    /// The crop a mask is resolved over is the clip's mapped bounds cut to
    /// the footprint of the draws that read it: never larger than either, and
    /// empty (failing closed) when they miss each other or nothing reads it.
    #[test]
    fn mask_crop_is_cut_to_the_consumer_footprint() {
        let window = (6016, 3384);
        let full = |size| MaskFootprint::from_scissor(None, size, AttachmentOrigin::ROOT);
        let damage = |x, y, w, h, size, (origin_x, origin_y): (i64, i64)| {
            MaskFootprint::from_scissor(
                Some(RootRect::new(x, y, w, h)),
                size,
                AttachmentOrigin::new(origin_x, origin_y),
            )
        };
        /// The row, the clip's root bounds, the root pixel of the attachment's first,
        /// the footprint and the crop expected.
        type Row = (
            &'static str,
            Option<Rect<f64>>,
            AttachmentOrigin,
            Option<MaskFootprint>,
            MaskCrop,
        );
        let rows: [Row; 9] = [
            (
                "the whole of the root's attachment reads it",
                Some(Rect::from_ltrb(10.5, 20.25, 100.5, 50.75)),
                AttachmentOrigin::ROOT,
                full((1024, 1024)),
                region((10, 20), (91, 31)),
            ),
            (
                "a partial frame's damage cuts a full-window clip",
                Some(Rect::from_ltrb(0.0, 0.0, 1024.0, 1024.0)),
                AttachmentOrigin::ROOT,
                damage(980, 980, 44, 44, (1024, 1024), (0, 0)),
                region((980, 980), (44, 44)),
            ),
            (
                "a footprint beside the clip",
                Some(Rect::from_ltrb(10.0, 10.0, 100.0, 100.0)),
                AttachmentOrigin::ROOT,
                damage(980, 980, 44, 44, (1024, 1024), (0, 0)),
                MaskCrop::Empty,
            ),
            (
                "no draw reads the mask",
                Some(Rect::from_ltrb(0.0, 0.0, 1024.0, 1024.0)),
                AttachmentOrigin::ROOT,
                None,
                MaskCrop::Empty,
            ),
            (
                "an empty clip",
                Some(Rect::ZERO),
                AttachmentOrigin::ROOT,
                full((1024, 1024)),
                MaskCrop::Empty,
            ),
            (
                "an unbounded clip takes the footprint",
                None,
                AttachmentOrigin::ROOT,
                damage(-8, 4, 20, 20, (16, 16), (0, 0)),
                region((0, 4), (12, 12)),
            ),
            (
                "an offscreen attachment whose pixel (0, 0) is root (300, 400)",
                Some(Rect::from_ltrb(310.0, 420.0, 350.0, 460.0)),
                AttachmentOrigin::new(300, 400),
                damage(320, 400, 100, 100, (64, 64), (300, 400)),
                region((20, 20), (30, 40)),
            ),
            (
                "a f64 edge a hair past the footprint never grows the crop",
                Some(Rect::from_ltrb(0.0, 0.0, 1000.00001, 8.0)),
                AttachmentOrigin::ROOT,
                damage(0, 0, 1000, 8, (1024, 1024), (0, 0)),
                region((0, 0), (1000, 8)),
            ),
            (
                "a 6K window clip read by one pixel",
                Some(Rect::from_ltrb(0.0, 0.0, 6016.0, 3384.0)),
                AttachmentOrigin::ROOT,
                damage(3000, 1500, 1, 1, window, (0, 0)),
                region((3000, 1500), (1, 1)),
            ),
        ];
        let mut failures = Vec::new();
        for (row, bounds, attachment, footprint, expected) in rows {
            let crop = mask_crop(bounds, attachment, footprint);
            if crop != expected {
                failures.push(format!("{row}: {crop:?}, expected {expected:?}"));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    /// A footprint is the attachment pixels replay's scissor clamp leaves,
    /// and a cached mask answers only the crops it contains.
    #[test]
    fn footprints_clamp_like_replay_and_crops_contain_their_requests() {
        assert_eq!(
            MaskFootprint::from_scissor(
                Some(RootRect::new(2000, 0, 8, 8)),
                (1024, 1024),
                AttachmentOrigin::ROOT
            ),
            None,
            "a scissor off the attachment is a skipped draw"
        );
        assert_eq!(
            MaskFootprint::from_scissor(
                Some(RootRect::new(0, 0, 8, 8)),
                (0, 1024),
                AttachmentOrigin::ROOT
            ),
            None
        );
        assert_eq!(
            MaskFootprint::from_scissor(None, (0, 16), AttachmentOrigin::ROOT),
            None
        );
        let a = MaskFootprint::from_scissor(
            Some(RootRect::new(0, 0, 4, 4)),
            (64, 64),
            AttachmentOrigin::ROOT,
        );
        let b = MaskFootprint::from_scissor(
            Some(RootRect::new(10, 20, 4, 4)),
            (64, 64),
            AttachmentOrigin::ROOT,
        );
        assert_eq!(
            MaskFootprint::union(a, b),
            MaskFootprint::from_scissor(
                Some(RootRect::new(0, 0, 14, 24)),
                (64, 64),
                AttachmentOrigin::ROOT
            )
        );
        assert_eq!(MaskFootprint::union(a, None), a);
        assert_eq!(MaskFootprint::union(None, b), b);

        let held = region((10, 10), (20, 20));
        let rows = [
            (held, true),
            (region((12, 12), (18, 18)), true),
            (region((12, 12), (19, 18)), false),
            (region((9, 10), (2, 2)), false),
            (MaskCrop::Empty, true),
        ];
        for (request, served) in rows {
            assert_eq!(held.contains(request), served, "{request:?}");
        }
        assert!(!MaskCrop::Empty.contains(held));
        assert!(MaskCrop::Empty.contains(MaskCrop::Empty));
    }

    /// A crop is the footprint only when it is every pixel of it: a crop cut
    /// smaller by the clip's bounds, an empty crop and a footprint of no pixel
    /// are not.
    #[test]
    fn a_crop_is_the_footprint_only_when_it_is_every_pixel_of_it() {
        let footprint = |left, top, right, bottom| {
            Some(MaskFootprint {
                left,
                top,
                right,
                bottom,
            })
        };
        let crop = region((40, 40), (48, 48));
        assert!(crop.is_footprint(footprint(40, 40, 88, 88)));
        assert!(!crop.is_footprint(footprint(0, 0, 128, 128)));
        assert!(!crop.is_footprint(footprint(40, 40, 88, 89)));
        assert!(!crop.is_footprint(footprint(41, 40, 89, 88)));
        assert!(!crop.is_footprint(None));
        assert!(!MaskCrop::Empty.is_footprint(footprint(0, 0, 1, 1)));
        assert!(!MaskCrop::Empty.is_footprint(None));
    }

    /// A clip contains its draws when its mask covers the crop whole and the
    /// crop is every pixel the draws write. A crop covered whole still clips
    /// draws that write past it: a bounded layer composites through its
    /// bounds' clip with no scissor, so its footprint is the whole attachment
    /// while the crop is the bounds.
    #[test]
    fn a_clip_contains_its_draws_only_when_its_mask_covers_their_footprint() {
        let layer = region((30, 30), (70, 70));
        let footprint = |left, top, right, bottom| {
            Some(MaskFootprint {
                left,
                top,
                right,
                bottom,
            })
        };
        let bounds = footprint(30, 30, 100, 100);
        let covers = |radius| {
            let clip = RRect::from_rect_circular(Rect::from_ltrb(0.0, 0.0, 70.0, 70.0), radius);
            let clip = ClipChain::default()
                .append(
                    ValidatedClip::rrect(clip).expect("finite"),
                    ValidatedAffine::try_new(glam::DMat4::IDENTITY).expect("finite"),
                    ClipOp::Intersect,
                    false,
                    &mut RecordingBudget::default_frame(),
                )
                .expect("within budget");
            let mut contours = ClipContours::default();
            clip.contours_into(glam::DVec2::ZERO, (70, 70), usize::MAX, &mut contours)
                .expect("finite");
            let mut tiles = MaskTiles::default();
            tiles
                .resolve(&contours, (70, 70), usize::MAX)
                .expect("no work is too much");
            tiles.cover(70 * 70)
        };
        let (whole, rounded) = (covers(0.0), covers(8.0));
        /// The row, the crop, the footprint, whether the mask covers the crop
        /// whole, the verdict.
        type Row = (&'static str, MaskCrop, Option<MaskFootprint>, bool, bool);
        let rows: [Row; 5] = [
            ("covered whole", layer, bounds, whole, true),
            (
                "the draws write past the crop",
                layer,
                footprint(0, 0, 128, 128),
                whole,
                false,
            ),
            ("rounded corners", layer, bounds, rounded, false),
            ("no draw writes a pixel", layer, None, whole, false),
            ("an empty crop", MaskCrop::Empty, bounds, whole, false),
        ];
        let failures: Vec<_> = rows
            .into_iter()
            .filter(|&(_, crop, footprint, mask, expected)| {
                contains_its_draws(crop, footprint, mask) != expected
            })
            .map(|(row, ..)| row)
            .collect();
        assert!(failures.is_empty(), "{failures:?}");
    }

    /// A contained crop the clip holds answers a later request only for draws
    /// confined to the crop asked for, inside the held one: it is all
    /// interior, but says nothing of the pixels past it.
    #[test]
    fn a_held_contained_crop_answers_only_draws_confined_to_a_crop_inside_it() {
        let footprint = |left, top, right, bottom| {
            Some(MaskFootprint {
                left,
                top,
                right,
                bottom,
            })
        };
        let held = [(region((32, 32), (64, 64)), CropBinding::Contained)];
        /// The row, the crop asked for, the footprint, whether it is answered.
        type Row = (&'static str, MaskCrop, Option<MaskFootprint>, bool);
        let rows: [Row; 6] = [
            (
                "the held crop itself",
                region((32, 32), (64, 64)),
                footprint(32, 32, 96, 96),
                true,
            ),
            (
                "draws confined to a crop inside it",
                region((40, 40), (16, 16)),
                footprint(40, 40, 56, 56),
                true,
            ),
            (
                "draws writing past a crop inside it",
                region((40, 40), (16, 16)),
                footprint(0, 0, 128, 128),
                false,
            ),
            (
                "a crop reaching past the held one",
                region((24, 40), (16, 16)),
                footprint(24, 40, 40, 56),
                false,
            ),
            (
                "no draw writes a pixel",
                region((40, 40), (16, 16)),
                None,
                false,
            ),
            ("an empty crop", MaskCrop::Empty, None, false),
        ];
        let failures: Vec<_> = rows
            .into_iter()
            .filter(|&(_, crop, footprint, expected)| {
                held_binding(&held, crop, footprint).is_some() != expected
            })
            .map(|(row, ..)| row)
            .collect();
        assert!(failures.is_empty(), "{failures:?}");
    }
}

#[cfg(all(test, feature = "testing"))]
mod clip_state_tests {
    use std::sync::Arc;

    use crate::{
        device::domain::DeviceDomain,
        pixel_space::AttachmentOrigin,
        replay::GpuReplay,
        resources::{GpuResources, texture_pool::TexturePool},
    };

    #[test]
    fn clip_replay_state_caches_32_unclipped_bindings_and_reclaims_its_scratch() {
        let (device, queue) = crate::tests::support::noop_device_and_queue();
        let pipelines =
            crate::tests::support::pipeline_set(&device, wgpu::TextureFormat::Rgba8UnormSrgb);
        let domain = DeviceDomain::new(Arc::clone(&device), queue);
        let mut resources = GpuResources::new(domain);
        let mut pool = TexturePool::with_capacity(Arc::clone(&device), 8);
        let mut replay = GpuReplay::new(&device, &pipelines, 64, 64);

        let mut bindings = Vec::with_capacity(32);
        for i in 0..32_u32 {
            replay.uniform_size = (64 + i * 8, 64);
            replay.attachment_origin = AttachmentOrigin::ROOT;
            bindings.push(
                replay
                    .prepare_unclipped_binding(&device, &pipelines, &mut resources)
                    .expect("unclipped binding fits quota"),
            );
        }

        // Touch slot 0 (`64x64`) so it promotes to MRU; slot 1 (`72x64`) becomes LRU.
        replay.uniform_size = (64, 64);
        let hit_0 = replay
            .prepare_unclipped_binding(&device, &pipelines, &mut resources)
            .expect("slot 0 hit");
        assert_eq!(hit_0, bindings[0]);

        // Insert a 33rd size (`512x64`), evicting LRU slot 1 (`72x64`).
        replay.uniform_size = (512, 64);
        let _ = replay
            .prepare_unclipped_binding(&device, &pipelines, &mut resources)
            .expect("33rd binding");

        replay.uniform_size = (64, 64);
        assert_eq!(
            replay
                .prepare_unclipped_binding(&device, &pipelines, &mut resources)
                .expect("promoted slot 0 stays cached"),
            bindings[0]
        );
        replay.uniform_size = (72, 64);
        assert_ne!(
            replay
                .prepare_unclipped_binding(&device, &pipelines, &mut resources)
                .expect("evicted slot 1 rebuilds"),
            bindings[1]
        );

        let mask = pool.acquire(16, 16, wgpu::TextureFormat::R8Unorm);
        let mask_bytes = mask.size_bytes();
        replay.hold_clip_mask(mask);
        assert_eq!(pool.idle_bytes(), 0);
        replay.finish_external_frame();
        assert_eq!(pool.idle_bytes(), mask_bytes);

        let reclaim_mask = pool.acquire(32, 32, wgpu::TextureFormat::R8Unorm);
        let reclaim_mask_bytes = reclaim_mask.size_bytes();
        replay.hold_clip_mask(reclaim_mask);
        assert_eq!(pool.idle_bytes(), mask_bytes);

        replay.clips.tiles.reserve(160);
        replay.clips.segment_bindings.reserve(16);
        assert!(replay.retained_scratch_capacity() >= 176);

        replay.reclaim();
        assert_eq!(
            pool.idle_bytes(),
            mask_bytes + reclaim_mask_bytes,
            "reclaim must release held frame masks back to the texture pool"
        );
        assert_eq!(replay.retained_scratch_capacity(), 0);
        assert_eq!(replay.clips.unclipped_bindings.len(), 0);
    }
}
