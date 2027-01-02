//! What `include/image_sample.wgsl` reads of an image's range (ADR-0477 §2):
//! the gain map, uploaded beside the image's texture in its texture-cache entry,
//! and the range's parameters.
//!
//! The parameters are a 6x1 `Rgba32Float` texture rather than a uniform buffer:
//! the shaders that sample an image already bind two uniform buffers in their
//! fragment stage, and the engine draws on a device whose
//! `max_uniform_buffers_per_shader_stage` is two.
//!
//! The binding holds no headroom: the weight of a gain map is computed in the
//! shader from the frame's headroom, so one binding serves every window.

use bytemuck::{Pod, Zeroable};
use flui_painting::paint::{GainMap, GainMapChannels, GainMapPixels, ImageRange};
use wgpu::util::DeviceExt as _;

use super::mipmap::PendingMipmaps;
use super::texture_cache::{Mean, Reduction, TexelStorage, first_level, level_sides};

/// The texels `image_range()` in `include/image_sample.wgsl` reads, in order:
/// `[mode, headroom_base, headroom_alternate, 0]`, then `gain_min`, `gain_max`,
/// `gamma`, `offset_base` and `offset_alternate`, each per channel in `xyz`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct ImageRangeParams {
    /// `mode` is 0 SDR, 1 HDR, 2 a one-channel gain map, 3 a gain map per channel.
    head: [f32; 4],
    gain_min: [f32; 4],
    gain_max: [f32; 4],
    gamma: [f32; 4],
    offset_base: [f32; 4],
    offset_alternate: [f32; 4],
}

/// The texels of [`ImageRangeParams`].
const PARAMS_TEXELS: u32 = 6;

const _: () = assert!(std::mem::size_of::<ImageRangeParams>() == 16 * PARAMS_TEXELS as usize);

impl ImageRangeParams {
    const SDR: Self = Self {
        head: [0.0; 4],
        gain_min: [0.0; 4],
        gain_max: [0.0; 4],
        gamma: [1.0; 4],
        offset_base: [0.0; 4],
        offset_alternate: [0.0; 4],
    };

    fn of(range: &ImageRange) -> Self {
        let lane = |values: [f32; 3]| [values[0], values[1], values[2], 0.0];
        match range {
            ImageRange::Hdr => Self {
                head: [1.0, 0.0, 0.0, 0.0],
                ..Self::SDR
            },
            ImageRange::GainMapped(gain_map) => {
                let metadata = gain_map.metadata();
                let mode = match gain_map.pixels().channels() {
                    GainMapChannels::Three => 3.0,
                    _ => 2.0,
                };
                Self {
                    head: [
                        mode,
                        metadata.headroom_base,
                        metadata.headroom_alternate,
                        0.0,
                    ],
                    gain_min: lane(metadata.gain_min),
                    gain_max: lane(metadata.gain_max),
                    gamma: lane(metadata.gamma),
                    offset_base: lane(metadata.offset_base),
                    offset_alternate: lane(metadata.offset_alternate),
                }
            }
            _ => Self::SDR,
        }
    }
}

/// An [`ImageRangeBinding`] uploaded to the device, its byte footprint, and any
/// multi-level gain-map texture awaiting GPU mipmap generation.
pub(crate) struct UploadedImageRange {
    pub(crate) binding: ImageRangeBinding,
    pub(crate) size_bytes: usize,
    pub(crate) pending_mipmap: Option<PendingMipmaps>,
}

/// Bindings 3 and 4 of a shader that samples an image (group 1 for 2D image
/// draws, image shaders and 3D PBR materials; group 0 for projective cards):
/// the gain map and the range's parameters.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ImageRangeBinding {
    pub(crate) map: wgpu::TextureView,
    pub(crate) params: wgpu::TextureView,
}

impl ImageRangeBinding {
    /// The map's binding in the group a shader samples its image from.
    pub(crate) const MAP_BINDING: u32 = 3;
    /// The parameters' binding in that group.
    pub(crate) const PARAMS_BINDING: u32 = 4;

    /// The layout entries of the map and the parameters, for a bind group layout
    /// whose shaders include `image_sample.wgsl`.
    pub(crate) fn layout_entries() -> [wgpu::BindGroupLayoutEntry; 2] {
        let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        [
            texture(Self::MAP_BINDING, true),
            texture(Self::PARAMS_BINDING, false),
        ]
    }

    /// The bind group entries of this binding, matching [`Self::layout_entries`].
    pub(crate) fn entries(&self) -> [wgpu::BindGroupEntry<'_>; 2] {
        [
            wgpu::BindGroupEntry {
                binding: Self::MAP_BINDING,
                resource: wgpu::BindingResource::TextureView(&self.map),
            },
            wgpu::BindGroupEntry {
                binding: Self::PARAMS_BINDING,
                resource: wgpu::BindingResource::TextureView(&self.params),
            },
        ]
    }

    /// This range with `map` in the place of the gain map, for a shader that reads another texture there
    /// (`texture_reading.wgsl`).
    pub(crate) fn with_map(&self, map: &wgpu::TextureView) -> Self {
        Self {
            map: map.clone(),
            params: self.params.clone(),
        }
    }

    /// The binding of an SDR image, or of a texture that is not an image: the
    /// shader returns the texel and never reads the one-texel map.
    pub(crate) fn sdr(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let map = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("SDR image range map"),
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
        Self {
            map,
            params: params(device, queue, &ImageRangeParams::SDR),
        }
    }

    /// The GPU bytes [`Self::upload`] allocates for `range` (`0` for SDR), with a map held as
    /// [`HeldMap::new`] tells.
    pub(crate) fn byte_size(range: &ImageRange, mip_chain: bool, max_side: u32) -> usize {
        match range {
            ImageRange::Sdr => 0,
            ImageRange::GainMapped(gain_map) => {
                HeldMap::new(gain_map.pixels(), mip_chain, max_side)
                    .size_bytes
                    .saturating_add(std::mem::size_of::<ImageRangeParams>())
            }
            _ => std::mem::size_of::<ImageRangeParams>(),
        }
    }

    /// The GPU textures [`Self::upload`] creates for `range` (`0` for SDR).
    pub(crate) const fn texture_count(range: &ImageRange) -> u64 {
        match range {
            ImageRange::Sdr => 0,
            ImageRange::GainMapped(_) => 2,
            _ => 1,
        }
    }

    /// The binding of `range` with its map uploaded, the bytes the map and the
    /// parameters take on the device, and any multi-level map texture awaiting GPU
    /// mipmap generation; `None` for an SDR image, which binds `sdr`. An HDR image
    /// has no map and binds `sdr`'s.
    pub(crate) fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        range: &ImageRange,
        sdr: &Self,
        mip_chain: bool,
        max_side: u32,
    ) -> Option<UploadedImageRange> {
        let (map, map_bytes, pending_mipmap) = match range {
            ImageRange::Sdr => return None,
            ImageRange::GainMapped(gain_map) => {
                upload_map(device, queue, gain_map, mip_chain, max_side)
            }
            _ => (sdr.map.clone(), 0, None),
        };
        let binding = Self {
            map,
            params: params(device, queue, &ImageRangeParams::of(range)),
        };
        Some(UploadedImageRange {
            binding,
            size_bytes: map_bytes + std::mem::size_of::<ImageRangeParams>(),
            pending_mipmap,
        })
    }
}

fn params(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    block: &ImageRangeParams,
) -> wgpu::TextureView {
    device
        .create_texture_with_data(
            queue,
            &wgpu::TextureDescriptor {
                label: Some("Image range parameters"),
                size: wgpu::Extent3d {
                    width: PARAMS_TEXELS,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba32Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytemuck::bytes_of(block),
        )
        .create_view(&wgpu::TextureViewDescriptor::default())
}

/// The texture a gain map is held in: from the first level of its chain that fits the device's
/// texture side, as an image is, with the levels after it where its image has them.
struct HeldMap {
    level: u32,
    sides: [u32; 2],
    mip_count: u32,
    size_bytes: usize,
}

impl HeldMap {
    fn new(pixels: &GainMapPixels, mip_chain: bool, max_side: u32) -> Self {
        let own = [pixels.width(), pixels.height()];
        let level = first_level(own, max_side);
        let sides = level_sides(own, level);
        let mip_count = if mip_chain {
            sides[0].max(sides[1]).ilog2() + 1
        } else {
            1
        };
        let base = sides[0] as usize * sides[1] as usize * pixels.channels().bytes_per_pixel();
        Self {
            level,
            sides,
            mip_count,
            size_bytes: if mip_count > 1 {
                base.saturating_add(base / 3)
            } else {
                base
            },
        }
    }
}

/// The map of `gain_map` as an `R8Unorm` or `Rgba8Unorm` texture, with its size
/// in bytes and any multi-level texture awaiting GPU mipmap generation.
fn upload_map(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    gain_map: &GainMap,
    mip_chain: bool,
    max_side: u32,
) -> (wgpu::TextureView, usize, Option<PendingMipmaps>) {
    let pixels = gain_map.pixels();
    let (format, texel_storage) = match pixels.channels() {
        GainMapChannels::Three => (wgpu::TextureFormat::Rgba8Unorm, TexelStorage::Rgba8),
        _ => (wgpu::TextureFormat::R8Unorm, TexelStorage::R8),
    };
    let HeldMap {
        level,
        sides: [width, height],
        mip_count,
        size_bytes,
    } = HeldMap::new(pixels, mip_chain, max_side);
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if mip_count > 1 {
        usage |= wgpu::TextureUsages::RENDER_ATTACHMENT;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Gain map"),
        size,
        mip_level_count: mip_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    if level > 0 {
        let own = [pixels.width(), pixels.height()];
        Reduction::new(
            pixels.data(),
            (texel_storage, Mean::Plain),
            own,
            [width, height],
        )
        .write(queue, &texture);
    } else {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            pixels.data(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                // A stored texel takes at most eight bytes.
                bytes_per_row: Some(texel_storage.bytes() as u32 * width),
                rows_per_image: Some(height),
            },
            size,
        );
    }
    let pending = (mip_count > 1).then(|| PendingMipmaps {
        texture: texture.clone(),
        image: [width, height],
        levels: mip_count,
        straight: false,
        cutoff: None,
    });
    (
        texture.create_view(&wgpu::TextureViewDescriptor::default()),
        size_bytes,
        pending,
    )
}
