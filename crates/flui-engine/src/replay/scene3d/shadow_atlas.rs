//! The depth textures the lights of a scene draw their shadows into (ADR-0573).

use smallvec::SmallVec;

use super::DEPTH_FORMAT;

/// Bytes of a texel of an atlas.
const TEXEL_BYTES: u64 = 4;

struct Atlas {
    size: (u32, u32),
    view: wgpu::TextureView,
    last_used_frame: u64,
}

impl Atlas {
    fn bytes(&self) -> u64 {
        u64::from(self.size.0) * u64::from(self.size.1) * TEXEL_BYTES
    }
}

/// One atlas of each size scenes ask for. The scenes of a frame share it: each
/// clears it, draws its lights into it and samples it before the next begins.
#[derive(Default)]
pub(super) struct ShadowAtlases {
    atlases: SmallVec<[Atlas; 1]>,
}

impl ShadowAtlases {
    /// The atlas of `size`, used in `frame`, and whether it was made for it.
    pub(super) fn ensure(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        frame: u64,
    ) -> (wgpu::TextureView, bool) {
        if let Some(atlas) = self.atlases.iter_mut().find(|atlas| atlas.size == size) {
            atlas.last_used_frame = frame;
            return (atlas.view.clone(), false);
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("FLUI Scene3d Shadow Atlas"),
            size: wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        self.atlases.push(Atlas {
            size,
            view: view.clone(),
            last_used_frame: frame,
        });
        (view, true)
    }

    /// Drops the atlases last used before `before`; answers their bytes.
    pub(super) fn evict_before(&mut self, before: u64) -> u64 {
        let held = self.bytes();
        self.atlases.retain(|atlas| atlas.last_used_frame >= before);
        held - self.bytes()
    }

    pub(super) fn bytes(&self) -> u64 {
        self.atlases.iter().map(Atlas::bytes).sum()
    }

    /// The frame the atlas unused the longest was last used in.
    pub(super) fn oldest(&self) -> Option<u64> {
        self.atlases.iter().map(|atlas| atlas.last_used_frame).min()
    }
}
