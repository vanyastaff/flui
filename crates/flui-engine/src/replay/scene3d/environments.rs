//! The environment maps of 3D scenes on the GPU: cubes the PBR shader reads its
//! reflections from (ADR-0569). An application filters a map once; here it is
//! uploaded the first time a scene draws with it and kept until the memory ledger
//! needs its bytes.

use std::num::NonZeroU64;

use flui_painting::scene3d::EnvironmentMap;
use rustc_hash::FxHashMap;

use crate::resources::memory::{DroppedBytes, MemoryClass};

/// `RGB9E5`, four bytes a texel: every device filters it, WebGL2 included.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgb9e5Ufloat;
const TEXEL_BYTES: u32 = 4;
const FACES: u32 = 6;

struct UploadedEnvironment {
    view: wgpu::TextureView,
    bytes: u64,
    last_used_frame: u64,
}

/// The uploaded maps by the id of each.
#[derive(Default)]
pub(super) struct EnvironmentMaps {
    maps: FxHashMap<NonZeroU64, UploadedEnvironment>,
    bytes: u64,
    /// The maps dropped since the last report, which work already submitted may
    /// still read.
    pub(super) dropped: DroppedBytes,
    /// The textures created since [`Self::take_creations`] last read them.
    creations: u64,
}

impl EnvironmentMaps {
    /// The cube of `map`, used in `frame`.
    pub(super) fn ensure(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        map: &EnvironmentMap,
        frame: u64,
    ) -> wgpu::TextureView {
        let (creations, bytes) = (&mut self.creations, &mut self.bytes);
        let uploaded_environment = self.maps.entry(map.id()).or_insert_with(|| {
            let size = map.texels().len() as u64 * u64::from(TEXEL_BYTES);
            *creations = creations.saturating_add(1);
            *bytes = bytes.saturating_add(size);
            UploadedEnvironment {
                view: upload(device, queue, map.face_size(), map.texels()),
                bytes: size,
                last_used_frame: frame,
            }
        });
        uploaded_environment.last_used_frame = frame;
        uploaded_environment.view.clone()
    }

    pub(super) fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The frame the least recently used map was last used in.
    pub(super) fn oldest(&self) -> Option<u64> {
        self.maps.values().map(|map| map.last_used_frame).min()
    }

    /// Drops the least recently used map; answers its bytes, zero where there is none.
    pub(super) fn drop_oldest(&mut self) -> u64 {
        let oldest = self
            .maps
            .iter()
            .min_by_key(|(_, map)| map.last_used_frame)
            .map(|(id, _)| *id);
        let Some(map) = oldest.and_then(|id| self.maps.remove(&id)) else {
            return 0;
        };
        self.bytes = self.bytes.saturating_sub(map.bytes);
        self.dropped.add(MemoryClass::Cache, map.bytes);
        map.bytes
    }

    /// The textures created since the last call.
    pub(super) fn take_creations(&mut self) -> u64 {
        std::mem::take(&mut self.creations)
    }
}

/// A cube of one black texel a face, for a scene without a map.
pub(super) fn black(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    upload(device, queue, 1, &[0; FACES as usize])
}

/// A cube whose sharpest level has faces of `face` texels, holding `texels`: level
/// after level, each its six faces.
fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    face: u32,
    texels: &[u32],
) -> wgpu::TextureView {
    let extent = |side: u32| wgpu::Extent3d {
        width: side,
        height: side,
        depth_or_array_layers: FACES,
    };
    let texels_of = |side: u32| (side * side * FACES) as usize;
    let mut levels = Vec::new();
    let mut rest = texels;
    let mut side = face;
    while !rest.is_empty() {
        let (level, after) = rest.split_at(texels_of(side));
        levels.push((side, level));
        rest = after;
        side /= 2;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("FLUI Scene3d Environment Map"),
        size: extent(face),
        mip_level_count: levels.len() as u32,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: Some(wgpu::TextureViewDimension::Cube),
    });
    for (level, (side, texels)) in levels.into_iter().enumerate() {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: level as u32,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(texels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * TEXEL_BYTES),
                rows_per_image: Some(side),
            },
            extent(side),
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::Cube),
        ..Default::default()
    })
}
