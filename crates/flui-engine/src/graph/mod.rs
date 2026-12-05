//! Unified declarative `RenderGraph` DAG for 2D and 3D passes.
//!
//! Resolves pass execution order, culls dead passes, folds standalone clear passes
//! into the first geometry pass, synthesizes `StoreOp::Discard` for transient TBDR
//! attachments after their final consumer, and aliases non-overlapping transient
//! textures onto shared physical [`crate::resources::texture_pool::PooledTexture`] slots.

pub(crate) mod compile;
pub(crate) mod node;
pub(crate) mod transient;

#[allow(
    unused_imports,
    reason = "public-to-crate graph surface used across P0-P2 stages"
)]
pub(crate) use compile::{
    CompiledColorAttachment, CompiledDepthAttachment, CompiledPass, CompiledSchedule,
    GraphCompileError, LivenessInterval,
};
#[allow(
    unused_imports,
    reason = "public-to-crate graph surface used across P0-P2 stages"
)]
pub(crate) use node::{
    ColorWriteDecl, DepthWriteDecl, GraphPassId, GraphPassNode, GraphTextureId, GraphTextureKind,
    GraphTextureNode, PassKind, TransientTextureDesc,
};
#[allow(
    unused_imports,
    reason = "public-to-crate graph surface used across P0-P2 stages"
)]
pub(crate) use transient::TransientBindings;

use smallvec::SmallVec;

/// Reusable per-frame declarative render graph.
///
/// Calling [`Self::reset`] between frames retains all internal `Vec` capacities,
/// so building and compiling a frame's pass DAG performs zero heap allocations
/// once warmed.
#[derive(Default, Debug)]
pub(crate) struct RenderGraph {
    textures: Vec<GraphTextureNode>,
    passes: Vec<GraphPassNode>,
    scratch: compile::CompileScratch,
    schedule: CompiledSchedule,
}

#[allow(
    dead_code,
    reason = "declarative DAG builder consumed by frame, filter, and 3D passes"
)]
impl RenderGraph {
    /// Create an empty reusable render graph.
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Clear nodes from the previous frame while preserving allocated capacity.
    pub(crate) fn reset(&mut self) {
        self.textures.clear();
        self.passes.clear();
        self.schedule.clear();
    }

    /// Import an external texture (swapchain view, retained target, or slot texture).
    pub(crate) fn import_texture(&mut self, label: &'static str, exported: bool) -> GraphTextureId {
        let id = GraphTextureId(self.textures.len() as u32);
        self.textures.push(GraphTextureNode {
            label,
            kind: GraphTextureKind::Imported { exported },
        });
        id
    }

    /// Declare a frame-transient virtual attachment eligible for aliasing and `Discard`.
    pub(crate) fn create_transient(
        &mut self,
        label: &'static str,
        desc: TransientTextureDesc,
    ) -> GraphTextureId {
        let id = GraphTextureId(self.textures.len() as u32);
        self.textures.push(GraphTextureNode {
            label,
            kind: GraphTextureKind::Transient(desc),
        });
        id
    }

    /// Add a pass to the graph using [`PassBuilder`].
    pub(crate) fn add_pass(
        &mut self,
        label: &'static str,
        kind: PassKind,
        build: impl FnOnce(&mut PassBuilder<'_>),
    ) -> GraphPassId {
        let id = GraphPassId(self.passes.len() as u32);
        let mut node = GraphPassNode {
            label,
            kind,
            reads: SmallVec::new(),
            color_writes: SmallVec::new(),
            depth_write: None,
            has_side_effects: false,
        };
        let mut builder = PassBuilder { node: &mut node };
        build(&mut builder);
        self.passes.push(node);
        id
    }

    /// Compile the recorded DAG into a topologically sorted, culled, merged schedule.
    pub(crate) fn compile(&mut self) -> Result<&CompiledSchedule, GraphCompileError> {
        compile::compile_graph(
            &self.textures,
            &self.passes,
            &mut self.scratch,
            &mut self.schedule,
        )?;
        Ok(&self.schedule)
    }

    /// Borrow the virtual texture table for transient materialization.
    pub(crate) fn textures(&self) -> &[GraphTextureNode] {
        &self.textures
    }
}

/// Scoped pass declaration builder passed to [`RenderGraph::add_pass`].
pub(crate) struct PassBuilder<'a> {
    node: &'a mut GraphPassNode,
}

#[allow(
    dead_code,
    reason = "builder methods used across 2D, filter, and 3D passes"
)]
impl PassBuilder<'_> {
    /// Declare that this pass samples or copies from `texture`.
    pub(crate) fn read(&mut self, texture: GraphTextureId) -> &mut Self {
        if !self.node.reads.contains(&texture) {
            self.node.reads.push(texture);
        }
        self
    }

    /// Declare a color attachment write on `target`.
    pub(crate) fn write_color(
        &mut self,
        target: GraphTextureId,
        clear_color: Option<wgpu::Color>,
    ) -> &mut Self {
        self.node.color_writes.push(ColorWriteDecl {
            target,
            clear_color,
            resolve_target: None,
        });
        self
    }

    /// Declare an MSAA color attachment write on `msaa_target` resolving into `resolve_target`.
    pub(crate) fn write_msaa_color(
        &mut self,
        msaa_target: GraphTextureId,
        resolve_target: GraphTextureId,
        clear_color: Option<wgpu::Color>,
    ) -> &mut Self {
        self.node.color_writes.push(ColorWriteDecl {
            target: msaa_target,
            clear_color,
            resolve_target: Some(resolve_target),
        });
        self
    }

    /// Declare a depth attachment write on `target`.
    pub(crate) fn write_depth(
        &mut self,
        target: GraphTextureId,
        clear_depth: Option<f32>,
    ) -> &mut Self {
        self.node.depth_write = Some(DepthWriteDecl {
            target,
            clear_depth,
        });
        self
    }

    /// Mark this pass as having observable side effects so dead-pass culling retains it.
    pub(crate) fn side_effect(&mut self) -> &mut Self {
        self.node.has_side_effects = true;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "testing")]
    use crate::resources::texture_pool::TexturePool;

    #[test]
    fn culls_dead_passes_and_folds_clear_into_first_geometry_pass() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let unused = graph.create_transient(
            "dead_offscreen",
            TransientTextureDesc {
                width: 256,
                height: 256,
                format: wgpu::TextureFormat::Rgba8Unorm,
                sample_count: 1,
            },
        );

        let _clear = graph.add_pass("frame_clear", PassKind::ClearOnly, |b| {
            b.write_color(surface, Some(wgpu::Color::BLACK));
        });
        let _dead = graph.add_pass("dead_blur", PassKind::Filter, |b| {
            b.write_color(unused, Some(wgpu::Color::TRANSPARENT));
        });
        let geom = graph.add_pass("ordered_geometry", PassKind::Render2d, |b| {
            b.write_color(surface, None);
        });

        let schedule = graph.compile().expect("valid DAG");
        assert_eq!(
            schedule.passes.len(),
            1,
            "clear folded and dead pass culled"
        );
        assert_eq!(schedule.passes[0].id, geom);
        assert_eq!(
            schedule.passes[0].color_attachments[0].load,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        );
        assert_eq!(
            schedule.passes[0].color_attachments[0].store,
            wgpu::StoreOp::Store
        );
    }

    #[test]
    fn preserves_clear_pass_when_next_consumer_reads_destination() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let snapshot = graph.create_transient(
            "backdrop_snapshot",
            TransientTextureDesc {
                width: 128,
                height: 128,
                format: wgpu::TextureFormat::Rgba8Unorm,
                sample_count: 1,
            },
        );

        let clear = graph.add_pass("frame_clear", PassKind::ClearOnly, |b| {
            b.write_color(surface, Some(wgpu::Color::WHITE));
        });
        let copy = graph.add_pass("backdrop_copy", PassKind::Copy, |b| {
            b.read(surface).write_color(snapshot, None);
        });
        let composite = graph.add_pass("backdrop_composite", PassKind::Composite, |b| {
            b.read(snapshot).write_color(surface, None);
        });

        let schedule = graph.compile().expect("valid DAG");
        assert_eq!(schedule.passes.len(), 3);
        assert_eq!(schedule.passes[0].id, clear);
        assert_eq!(schedule.passes[1].id, copy);
        assert_eq!(schedule.passes[2].id, composite);
    }

    #[test]
    fn synthesizes_tbdr_discard_and_aliases_disjoint_transients() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let desc = TransientTextureDesc {
            width: 512,
            height: 512,
            format: wgpu::TextureFormat::Rgba8Unorm,
            sample_count: 1,
        };
        let depth_desc = TransientTextureDesc {
            width: 512,
            height: 512,
            format: wgpu::TextureFormat::Depth32Float,
            sample_count: 1,
        };

        let t0 = graph.create_transient("filter_stage_0", desc);
        let t1 = graph.create_transient("filter_stage_1", desc);
        let t2 = graph.create_transient("filter_stage_2", desc);
        let t3 = graph.create_transient("filter_stage_3", desc);
        let depth = graph.create_transient("scene_3d_depth", depth_desc);

        // Pass 0: 3D scene writes t0 + depth (depth is never read again -> Discard!).
        graph.add_pass("scene_3d", PassKind::Render3d, |b| {
            b.write_color(t0, Some(wgpu::Color::TRANSPARENT))
                .write_depth(depth, Some(1.0));
        });
        // Pass 1: t0 -> t1
        graph.add_pass("blur_h1", PassKind::Filter, |b| {
            b.read(t0).write_color(t1, None);
        });
        // Pass 2: t1 -> t2 (t0 is dead before step 2 -> t2 aliases t0's physical slot!)
        graph.add_pass("blur_v1", PassKind::Filter, |b| {
            b.read(t1).write_color(t2, None);
        });
        // Pass 3: t2 -> t3 (t1 is dead before step 3 -> t3 aliases t1's physical slot!)
        graph.add_pass("color_matrix", PassKind::Filter, |b| {
            b.read(t2).write_color(t3, None);
        });
        // Pass 4: composite t3 -> surface
        graph.add_pass("composite_to_2d", PassKind::Composite, |b| {
            b.read(t3).write_color(surface, Some(wgpu::Color::BLACK));
        });

        let schedule = graph.compile().expect("valid DAG");
        assert_eq!(schedule.passes.len(), 5);

        // Transient depth attachment is never sampled later -> StoreOp::Discard!
        let depth_att = schedule.passes[0]
            .depth_attachment
            .expect("depth attachment present");
        assert_eq!(depth_att.store, wgpu::StoreOp::Discard);

        // 4 sequential color transients + 1 depth transient:
        // The 4 color transients must pack into at most 2 physical RGBA8 slots!
        let color_slots: std::collections::BTreeSet<usize> = schedule
            .transients
            .iter()
            .filter(|i| i.texture != depth)
            .map(|i| i.physical_slot)
            .collect();
        assert_eq!(
            color_slots.len(),
            2,
            "4-stage filter chain must alias into 2 physical textures, got {:?}",
            schedule.transients
        );
    }

    #[test]
    fn detects_dependency_cycle() {
        let mut graph = RenderGraph::new();
        let a = graph.import_texture("a", true);
        graph.add_pass("self_loop", PassKind::Filter, |b| {
            b.read(a).write_color(a, None);
        });
        assert_eq!(graph.compile(), Err(GraphCompileError::CycleDetected));
    }

    #[cfg(feature = "testing")]
    #[test]
    fn transient_bindings_materialize_only_aliased_pool_textures() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::NOOP,
            backend_options: wgpu::BackendOptions {
                noop: wgpu::NoopBackendOptions::enabled(),
                ..Default::default()
            },
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .expect("noop adapter");
        let (device, _queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("noop device");
        let mut pool = TexturePool::with_capacity(std::sync::Arc::new(device), 16);

        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let desc = TransientTextureDesc {
            width: 256,
            height: 256,
            format: wgpu::TextureFormat::Rgba8Unorm,
            sample_count: 1,
        };
        let a = graph.create_transient("a", desc);
        let b = graph.create_transient("b", desc);
        let c = graph.create_transient("c", desc);
        graph.add_pass("p0", PassKind::Render2d, |p| {
            p.write_color(a, Some(wgpu::Color::TRANSPARENT));
        });
        graph.add_pass("p1", PassKind::Filter, |p| {
            p.read(a).write_color(b, None);
        });
        graph.add_pass("p2", PassKind::Filter, |p| {
            p.read(b).write_color(c, None);
        });
        graph.add_pass("p3", PassKind::Composite, |p| {
            p.read(c).write_color(surface, Some(wgpu::Color::BLACK));
        });

        let schedule = graph.compile().expect("compiles");
        let mut bindings = TransientBindings::default();
        // Borrow split via clone of schedule summary or calling before reset:
        // `graph.compile()` returned `&CompiledSchedule`, so inspect via helper.
        let _ = schedule;
        bindings.materialize(&graph.textures, &graph.schedule, &mut pool);
        assert_eq!(bindings.physical_count(), 2);
        bindings.release();
    }
}
