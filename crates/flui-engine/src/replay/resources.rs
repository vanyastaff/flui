//! Cross-frame replay state owned by `FramePainter` beside `GpuResources`
//! (ADR-0458 §3 M12, superseding ADR-0429 §1 for the owner of `FrameGraph`).
//!
//! `FrameGraph`, `LutCache`, `Scene3dResources` and `SceneImageHolder` are
//! read and mutated exclusively by replay; keeping them on row 7 lets
//! `resources` (row 2) stay free of `filters`, `graph`, `record` and `replay`.

#[cfg(all(test, feature = "testing"))]
use crate::filters::lut::CachedLutGpu;
use crate::{
    device::phases::{ContentPhases, Phase},
    filters::lut::LutCache,
    graph::{FrameGraph, compile::CompileError, frame::FrameAttachment},
    record::command_ir::DrawItem,
    replay::scene3d::{Scene3dResources, SceneImageHolder},
    resources::{memory::MemoryHolder, texture_pool::TexturePool},
};

/// Cross-frame state owned by `FramePainter` beside `GpuResources` and lent to
/// `GpuReplay` for each frame and memory pass (ADR-0458 §3 M12).
pub(crate) struct ReplayResources {
    /// The frame's one render graph and its bound transients (ADR-0429).
    frame_graph: FrameGraph,
    /// Bounded LRU cache of 1D and 3D GPU color lookup textures keyed by `ColorLut::id()`.
    luts: LutCache,
    /// Persistent 3D mesh buffers, shadow map, and MSAA / Depth / WBOIT attachments.
    scene3d: Scene3dResources,
    /// The still scenes' images each window keeps, lent by the GPU context
    /// for a draw or a memory pass (ADR-0473).
    scene_images: SceneImageHolder,
}

impl ReplayResources {
    /// Constructs replay resources for `device` with zero GPU textures
    /// allocated up front.
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        Self {
            frame_graph: FrameGraph::default(),
            luts: LutCache::new(),
            scene3d: Scene3dResources::new(device),
            scene_images: SceneImageHolder::default(),
        }
    }

    /// The frame's render graph, for replay to find a lowered op's stages.
    pub(crate) fn frame_graph(&self) -> &FrameGraph {
        &self.frame_graph
    }

    /// Lowers `items` onto the frame graph and binds its transients from
    /// `layer_pool` (ADR-0429), adding the time it took to `content_phases`.
    pub(crate) fn lower_frame(
        &mut self,
        items: &mut [DrawItem],
        root: FrameAttachment,
        format: wgpu::TextureFormat,
        max_extent: u32,
        layer_pool: &mut TexturePool,
        content_phases: &mut ContentPhases,
    ) -> Result<(), CompileError> {
        let _phase = Phase::Lower.span().entered();
        let started = web_time::Instant::now();
        let lowered = self
            .frame_graph
            .lower(items, root, format, max_extent, layer_pool);
        content_phases.lower(started.elapsed());
        lowered
    }

    /// Returns the frame graph's bound textures to `layer_pool`.
    pub(crate) fn release_frame_graph(&mut self, layer_pool: &mut TexturePool) {
        self.frame_graph.release(layer_pool);
    }

    /// Returns the frame graph's bound textures and any live 3D textures held
    /// by prepared scenes to `layer_pool` so a subsequent pool eviction can
    /// drop them (ADR-0458 §3 M12).
    pub(crate) fn reclaim(&mut self, layer_pool: &mut TexturePool) {
        self.frame_graph.release(layer_pool);
        self.release_scene3d_live(0, layer_pool);
    }

    /// Lets the 3D scenes' scratch go, under critical memory pressure.
    pub(crate) fn release_scene3d_scratch(&mut self) {
        self.scene3d.release_scratch();
    }

    /// Returns the live surfaces that prepared scenes sample to `layer_pool`,
    /// from position `from` on (ADR-0432).
    pub(crate) fn release_scene3d_live(&mut self, from: usize, layer_pool: &mut TexturePool) {
        let from = from.min(self.scene3d.held_live.len());
        for texture in self.scene3d.held_live.drain(from..) {
            layer_pool.release(texture);
        }
    }

    /// Exclusive access to the LUT cache.
    pub(crate) fn luts_mut(&mut self) -> &mut LutCache {
        &mut self.luts
    }

    /// Fetch or upload the GPU texture for `lut` (bounded at `32` LRU entries).
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn get_or_upload_lut(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        lut: &flui_painting::paint::ColorLut,
    ) -> &CachedLutGpu {
        self.luts.get_or_upload(device, queue, lut)
    }

    /// The memory holders owned by replay, borrowed apart for the painter's
    /// unified memory ledger pass (ADR-0461).
    pub(crate) fn memory_holders(&mut self) -> [&mut dyn MemoryHolder; 3] {
        [&mut self.luts, &mut self.scene3d, &mut self.scene_images]
    }

    /// Textures created by LUT uploads and 3D scenes since the last take.
    pub(crate) fn take_texture_creations(&mut self) -> u64 {
        self.luts
            .take_creations()
            .saturating_add(self.scene3d.take_texture_creations())
            .saturating_add(self.scene_images.take_creations())
    }

    /// Bind groups created by 3D scenes since the last take.
    pub(crate) fn take_bind_group_creations(&mut self) -> u64 {
        self.scene3d.take_bind_group_creations()
    }

    /// Holds a texture of `layer_pool` as a filter transient, as a filter pass
    /// that unwound before its release leaves it.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn hold_filter_transient(&mut self, layer_pool: &mut TexturePool) {
        let texture = layer_pool.acquire(32, 32, wgpu::TextureFormat::Rgba8Unorm);
        self.frame_graph.hold(texture);
    }

    /// Shared access to the 3D scene resources.
    pub(crate) fn scene3d(&self) -> &Scene3dResources {
        &self.scene3d
    }

    /// Exclusive access to the 3D scene resources.
    pub(crate) fn scene3d_mut(&mut self) -> &mut Scene3dResources {
        &mut self.scene3d
    }

    /// Exclusive access to the kept 3D scene images holder.
    pub(crate) fn scene_images_mut(&mut self) -> &mut SceneImageHolder {
        &mut self.scene_images
    }
}
