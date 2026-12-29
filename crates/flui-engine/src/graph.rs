//! Declarative `RenderGraph` DAG for the offscreen passes of 2D content (ADR-0429, ADR-0414).
//!
//! Keeps passes in declaration order (RAW and WAW edges only point forward),
//! culls dead passes, rejects reads of unwritten transient textures, synthesizes
//! `StoreOp::Discard` for transient TBDR attachments after their final touch,
//! and aliases non-overlapping transient textures onto shared physical
//! [`crate::resources::texture_pool::PooledTexture`] slots. [`FrameGraph`]
//! lowers a frame's 2D offscreen stages onto one such graph.

pub(crate) mod compile;
pub(crate) mod frame;
pub(crate) mod node;
pub(crate) mod transient;

#[cfg(test)]
use compile::CompileError;
pub(crate) use compile::Schedule;
pub(crate) use frame::{FrameGraph, PassTarget};
pub(crate) use node::{
    ColorWriteDecl, PassId, PassKind, PassNode, TextureBacking, TextureHandle, TextureNode,
    TransientTextureDesc,
};
pub(crate) use transient::TransientBindings;

use smallvec::SmallVec;

/// Reusable per-frame declarative render graph.
///
/// Calling [`Self::reset`] between frames retains all internal `Vec` capacities,
/// so building and compiling a frame's pass DAG performs zero heap allocations
/// once warmed.
#[derive(Default, Debug)]
pub(crate) struct RenderGraph {
    textures: Vec<TextureNode>,
    passes: Vec<PassNode>,
    /// What the passes read, one after another: [`PassNode::reads`] names the part of each.
    reads: Vec<TextureHandle>,
    scratch: compile::CompileScratch,
    schedule: Schedule,
}

impl RenderGraph {
    /// Create an empty reusable render graph.
    #[cfg(test)]
    #[must_use]
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Clear nodes from the previous frame while preserving allocated capacity.
    pub(crate) fn reset(&mut self) {
        self.textures.clear();
        self.passes.clear();
        self.reads.clear();
        self.schedule.clear();
    }

    /// Import an external texture (swapchain view, retained target, or slot texture).
    pub(crate) fn import_texture(&mut self, label: &'static str, exported: bool) -> TextureHandle {
        let id = TextureHandle(self.textures.len() as u32);
        self.textures.push(TextureNode {
            label,
            kind: TextureBacking::Imported { exported },
        });
        id
    }

    /// Declare a frame-transient virtual attachment eligible for aliasing and `Discard`.
    pub(crate) fn create_transient(
        &mut self,
        label: &'static str,
        desc: TransientTextureDesc,
    ) -> TextureHandle {
        let id = TextureHandle(self.textures.len() as u32);
        self.textures.push(TextureNode {
            label,
            kind: TextureBacking::Transient(desc),
        });
        id
    }

    /// Add a pass to the graph using [`PassBuilder`].
    pub(crate) fn add_pass(
        &mut self,
        label: &'static str,
        kind: PassKind,
        build: impl FnOnce(&mut PassBuilder<'_>),
    ) -> PassId {
        let id = PassId(self.passes.len() as u32);
        let mut node = PassNode {
            label,
            kind,
            reads: self.reads.len()..self.reads.len(),
            color_writes: SmallVec::new(),
        };
        let mut builder = PassBuilder {
            node: &mut node,
            reads: &mut self.reads,
        };
        build(&mut builder);
        self.passes.push(node);
        id
    }

    /// Compile the recorded DAG into a culled schedule in declaration order.
    pub(crate) fn compile(&mut self) -> Result<&Schedule, compile::CompileError> {
        compile::compile_graph(
            &self.textures,
            &self.passes,
            &self.reads,
            &mut self.scratch,
            &mut self.schedule,
        )?;
        Ok(&self.schedule)
    }

    /// Number of passes declared since the last [`Self::reset`].
    pub(crate) fn pass_count(&self) -> usize {
        self.passes.len()
    }

    /// The declared pass `id`, for tests that compare it against the compiled schedule.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn pass(&self, id: PassId) -> &PassNode {
        &self.passes[id.0 as usize]
    }

    /// What `pass` reads.
    #[cfg(all(test, feature = "testing"))]
    pub(crate) fn reads_of(&self, pass: &PassNode) -> &[TextureHandle] {
        &self.reads[pass.reads.clone()]
    }

    /// Borrow the virtual texture table and compiled schedule simultaneously.
    pub(crate) fn textures_and_schedule(&self) -> (&[TextureNode], &Schedule) {
        (&self.textures, &self.schedule)
    }
}

/// Scoped pass declaration builder passed to [`RenderGraph::add_pass`].
pub(crate) struct PassBuilder<'a> {
    node: &'a mut PassNode,
    reads: &'a mut Vec<TextureHandle>,
}

impl PassBuilder<'_> {
    /// Declare that this pass samples or copies from `texture`.
    pub(crate) fn read(&mut self, texture: TextureHandle) -> &mut Self {
        if !self.reads[self.node.reads.clone()].contains(&texture) {
            self.reads.push(texture);
            self.node.reads.end = self.reads.len();
        }
        self
    }

    /// Declare a color attachment write on `target`.
    pub(crate) fn write_color(
        &mut self,
        target: TextureHandle,
        clear_color: Option<wgpu::Color>,
    ) -> &mut Self {
        self.node.color_writes.push(ColorWriteDecl {
            target,
            clear_color,
        });
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "testing")]
    use crate::resources::texture_pool::TexturePool;

    const TRANSIENT_256: TransientTextureDesc = TransientTextureDesc {
        width: 256,
        height: 256,
        format: wgpu::TextureFormat::Rgba8Unorm,
    };

    #[test]
    fn culls_unread_transient_writes() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let unused = graph.create_transient("dead_offscreen", TRANSIENT_256);
        let dead_chain_src = graph.create_transient("dead_chain_src", TRANSIENT_256);
        let dead_chain_dst = graph.create_transient("dead_chain_dst", TRANSIENT_256);
        let dead_copied = graph.create_transient("dead_copied", TRANSIENT_256);
        let live_stage = graph.create_transient("live_stage", TRANSIENT_256);

        let bg = graph.add_pass("background", PassKind::Render2d, |b| {
            b.write_color(surface, Some(wgpu::Color::BLACK));
        });
        let _dead_single = graph.add_pass("dead_blur", PassKind::Filter, |b| {
            b.write_color(unused, Some(wgpu::Color::TRANSPARENT));
        });
        let _dead_first = graph.add_pass("dead_chain_0", PassKind::Render2d, |b| {
            b.write_color(dead_chain_src, Some(wgpu::Color::TRANSPARENT));
        });
        let _dead_second = graph.add_pass("dead_chain_1", PassKind::Filter, |b| {
            b.read(dead_chain_src).write_color(dead_chain_dst, None);
        });
        // Reading a live attachment into an unread transient (like an unused
        // copy of a backdrop) must still be culled even when a later pass
        // writes the attachment.
        let _dead_copy = graph.add_pass("dead_backdrop_copy", PassKind::Copy, |b| {
            b.read(surface).write_color(dead_copied, None);
        });
        let live_produce = graph.add_pass("live_produce", PassKind::Render2d, |b| {
            b.write_color(live_stage, Some(wgpu::Color::TRANSPARENT));
        });
        let live_composite = graph.add_pass("live_composite", PassKind::Composite, |b| {
            b.read(live_stage).write_color(surface, None);
        });

        let schedule = graph.compile().expect("valid DAG");
        let scheduled_ids: Vec<PassId> = schedule.passes.iter().map(|p| p.id).collect();
        assert_eq!(scheduled_ids, vec![bg, live_produce, live_composite]);
        assert_eq!(
            schedule.passes[0].color_attachments[0].load,
            wgpu::LoadOp::Clear(wgpu::Color::BLACK)
        );
        assert_eq!(
            schedule.passes[0].color_attachments[0].store,
            wgpu::StoreOp::Store
        );
        assert_eq!(
            schedule.passes[2].color_attachments[0].load,
            wgpu::LoadOp::Load
        );
        assert_eq!(
            schedule.transients.len(),
            1,
            "unread transient writes must produce no liveness interval: {:?}",
            schedule.transients
        );
        assert_eq!(schedule.transients[0].texture, live_stage);

        #[cfg(feature = "testing")]
        {
            let device = crate::tests::support::noop_device();
            let mut pool = TexturePool::with_capacity(device, 8);
            let mut bindings = TransientBindings::default();
            bindings.materialize(&graph.textures, &graph.schedule, &mut pool);
            assert_eq!(bindings.physical_count(), 1);
            assert!(bindings.get(unused).is_none());
            assert!(bindings.get(dead_chain_src).is_none());
            assert!(bindings.get(dead_chain_dst).is_none());
            assert!(bindings.get(dead_copied).is_none());
            assert!(bindings.get(live_stage).is_some());
            bindings.release();
        }
    }

    #[test]
    fn rejects_transient_read_without_preceding_writer() {
        // 1. Transient texture that no pass ever writes.
        let mut unwritten_graph = RenderGraph::new();
        let surface = unwritten_graph.import_texture("surface", true);
        let stale = unwritten_graph.create_transient("unwritten_transient", TRANSIENT_256);
        unwritten_graph.add_pass("sample_unwritten", PassKind::Composite, |b| {
            b.read(stale).write_color(surface, None);
        });
        assert_eq!(
            unwritten_graph.compile(),
            Err(CompileError::UnwrittenTransient(stale))
        );
        assert_eq!(unwritten_graph.schedule, Schedule::default());

        #[cfg(feature = "testing")]
        {
            let device = crate::tests::support::noop_device();
            let mut pool = TexturePool::with_capacity(device, 8);
            let mut bindings = TransientBindings::default();
            bindings.materialize(
                &unwritten_graph.textures,
                &unwritten_graph.schedule,
                &mut pool,
            );
            assert_eq!(bindings.physical_count(), 0);
            assert!(bindings.get(stale).is_none());
        }

        // 2. Transient texture read before its first writer in declaration order.
        let mut late_writer_graph = RenderGraph::new();
        let surface = late_writer_graph.import_texture("surface", true);
        let late = late_writer_graph.create_transient("late_transient", TRANSIENT_256);
        late_writer_graph.add_pass("read_before_write", PassKind::Composite, |b| {
            b.read(late).write_color(surface, None);
        });
        late_writer_graph.add_pass("write_too_late", PassKind::Render2d, |b| {
            b.write_color(late, Some(wgpu::Color::TRANSPARENT));
        });
        assert_eq!(
            late_writer_graph.compile(),
            Err(CompileError::UnwrittenTransient(late))
        );
    }

    #[test]
    fn rejects_invalid_texture_handles() {
        let bogus = TextureHandle(7);

        let mut bad_read = RenderGraph::new();
        let s = bad_read.import_texture("surface", true);
        bad_read.add_pass("bad_read", PassKind::Composite, |b| {
            b.read(bogus).write_color(s, None);
        });
        assert_eq!(bad_read.compile(), Err(CompileError::InvalidTexture(bogus)));

        let mut bad_color = RenderGraph::new();
        bad_color.add_pass("bad_color", PassKind::Render2d, |b| {
            b.write_color(bogus, None);
        });
        assert_eq!(
            bad_color.compile(),
            Err(CompileError::InvalidTexture(bogus))
        );
    }

    #[test]
    fn preserves_declaration_order_across_destination_reads_and_writes() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let snapshot = graph.create_transient(
            "backdrop_snapshot",
            TransientTextureDesc {
                width: 128,
                height: 128,
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
        );

        let clear = graph.add_pass("frame_clear", PassKind::Render2d, |b| {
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
        assert_eq!(
            schedule.passes[1].color_attachments[0].load,
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
            "first write to transient without explicit clear color clears to transparent"
        );
    }

    #[test]
    fn keeps_declaration_order_between_reader_and_later_overwriter() {
        let mut graph = RenderGraph::new();
        let imported_src = graph.import_texture("imported_src", false);
        let surface = graph.import_texture("surface", true);
        let copy_buf = graph.create_transient(
            "copy_buf",
            TransientTextureDesc {
                width: 64,
                height: 64,
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
        );

        let reader = graph.add_pass("read_imported_before_overwrite", PassKind::Filter, |b| {
            b.read(imported_src).write_color(copy_buf, None);
        });
        let overwriter = graph.add_pass("overwrite_imported", PassKind::Render2d, |b| {
            b.write_color(imported_src, Some(wgpu::Color::RED));
        });
        let combine = graph.add_pass("combine_both", PassKind::Composite, |b| {
            b.read(imported_src)
                .read(copy_buf)
                .write_color(surface, Some(wgpu::Color::BLACK));
        });

        let schedule = graph.compile().expect("declaration-order DAG compiles");
        let order: Vec<PassId> = schedule.passes.iter().map(|p| p.id).collect();
        let reader_pos = order.iter().position(|&id| id == reader).unwrap();
        let writer_pos = order.iter().position(|&id| id == overwriter).unwrap();
        let combine_pos = order.iter().position(|&id| id == combine).unwrap();
        assert!(
            reader_pos < writer_pos && writer_pos < combine_pos,
            "declaration order must keep reader ({reader_pos}) before overwriter ({writer_pos}): {order:?}"
        );
    }

    #[test]
    fn synthesizes_tbdr_discard_and_aliases_disjoint_transients() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let t0 = graph.create_transient("filter_stage_0", TRANSIENT_256);
        let t1 = graph.create_transient("filter_stage_1", TRANSIENT_256);
        let t2 = graph.create_transient("filter_stage_2", TRANSIENT_256);
        let t3 = graph.create_transient("filter_stage_3", TRANSIENT_256);
        let unread = graph.create_transient("unread_second_output", TRANSIENT_256);

        graph.add_pass("draw", PassKind::Render2d, |b| {
            b.write_color(t0, Some(wgpu::Color::TRANSPARENT))
                .write_color(unread, None);
        });
        graph.add_pass("blur_h1", PassKind::Filter, |b| {
            b.read(t0).write_color(t1, None);
        });
        graph.add_pass("blur_v1", PassKind::Filter, |b| {
            b.read(t1).write_color(t2, None);
        });
        graph.add_pass("color_matrix", PassKind::Filter, |b| {
            b.read(t2).write_color(t3, None);
        });
        graph.add_pass("composite_to_2d", PassKind::Composite, |b| {
            b.read(t3).write_color(surface, Some(wgpu::Color::BLACK));
        });

        let schedule = graph.compile().expect("valid DAG");
        assert_eq!(schedule.passes.len(), 5);
        let stores: Vec<wgpu::StoreOp> = schedule.passes[0]
            .color_attachments
            .iter()
            .map(|attachment| attachment.store)
            .collect();
        assert_eq!(
            stores,
            [wgpu::StoreOp::Store, wgpu::StoreOp::Discard],
            "what a later pass reads is written back, what none reads is not"
        );

        let color_slots: std::collections::BTreeSet<usize> = schedule
            .transients
            .iter()
            .filter(|i| i.texture != unread)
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
        let other = graph.import_texture("other", true);
        graph.add_pass("reads_one_of_two_it_writes", PassKind::Filter, |b| {
            b.read(a).write_color(other, None).write_color(a, None);
        });
        assert_eq!(graph.compile(), Err(CompileError::CycleDetected));
    }

    #[cfg(feature = "testing")]
    #[test]
    fn transient_bindings_materialize_only_aliased_pool_textures() {
        let device = crate::tests::support::noop_device();
        let mut pool = TexturePool::with_capacity(device, 16);

        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let desc = TransientTextureDesc {
            width: 256,
            height: 256,
            format: wgpu::TextureFormat::Rgba8Unorm,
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

        let _ = graph.compile().expect("compiles");
        let mut bindings = TransientBindings::default();
        bindings.materialize(&graph.textures, &graph.schedule, &mut pool);
        assert_eq!(bindings.physical_count(), 2);
        bindings.release();
    }

    #[test]
    fn a_transient_drawn_over_is_kept_and_loaded_not_cleared() {
        let mut graph = RenderGraph::new();
        let surface = graph.import_texture("surface", true);
        let layer = graph.create_transient("layer", TRANSIENT_256);

        graph.add_pass("draw", PassKind::Render2d, |p| {
            p.write_color(layer, Some(wgpu::Color::TRANSPARENT));
        });
        graph.add_pass("overlay", PassKind::Render2d, |p| {
            p.write_color(layer, None);
        });
        graph.add_pass("present", PassKind::Composite, |p| {
            p.read(layer).write_color(surface, None);
        });

        let schedule = graph.compile().expect("compiles");
        let [draw, overlay, _present] = schedule.passes.as_slice() else {
            panic!("no pass is dead: {:?}", schedule.passes);
        };
        assert_eq!(draw.color_attachments[0].store, wgpu::StoreOp::Store);
        assert_eq!(overlay.color_attachments[0].load, wgpu::LoadOp::Load);
        assert_eq!(overlay.color_attachments[0].store, wgpu::StoreOp::Store);
    }
}
