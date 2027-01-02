//! Declaration-order scheduling, dead-pass culling, transient aliasing, and TBDR load/store synthesis.

use std::ops::Range;

use smallvec::SmallVec;

use super::node::{
    PassId, PassKind, PassNode, TextureBacking, TextureHandle, TextureNode, TransientTextureDesc,
};

/// Graph compilation error when a pass names an invalid, unwritten, or cyclic texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompileError {
    /// A virtual texture handle referenced by a pass does not exist in the graph.
    InvalidTexture(TextureHandle),
    /// A pass reads a transient texture that no earlier pass writes.
    UnwrittenTransient(TextureHandle),
    /// A pass reads a texture it also writes, the one cycle a graph whose
    /// edges point from an earlier pass to a later one can hold.
    CycleDetected,
}

/// Synthesized attachment operations for a compiled color target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CompiledColorAttachment {
    pub(crate) target: TextureHandle,
    pub(crate) load: wgpu::LoadOp<wgpu::Color>,
    pub(crate) store: wgpu::StoreOp,
}

/// One scheduled pass, in declaration order, after dead-pass culling.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompiledPass {
    pub(crate) id: PassId,
    pub(crate) label: &'static str,
    pub(crate) kind: PassKind,
    pub(crate) color_attachments: SmallVec<[CompiledColorAttachment; 2]>,
}

/// Inclusive `[first_step, last_step]` execution interval of a transient texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LivenessInterval {
    pub(crate) texture: TextureHandle,
    pub(crate) first_step: usize,
    pub(crate) last_step: usize,
    /// Physical alias slot assigned by the interval packer (`0..physical_count`).
    pub(crate) physical_slot: usize,
}

/// Reusable scratch buffers so `RenderGraph::compile` performs zero heap
/// allocations on warm frames once capacity settles.
#[derive(Default, Debug)]
pub(crate) struct CompileScratch {
    last_writer: Vec<Option<usize>>,
    pred_edges: Vec<usize>,
    pred_ranges: Vec<Range<usize>>,
    live_pass: Vec<bool>,
    has_initialized: Vec<bool>,
    first_touch_step: Vec<Option<usize>>,
    last_touch_step: Vec<Option<usize>>,
    physical_slots: Vec<(TransientTextureDesc, usize)>,
}

/// Compiled execution schedule and transient liveness table.
#[derive(Default, Debug, PartialEq)]
pub(crate) struct Schedule {
    pub(crate) passes: Vec<CompiledPass>,
    pub(crate) transients: Vec<LivenessInterval>,
}

impl Schedule {
    pub(crate) fn clear(&mut self) {
        self.passes.clear();
        self.transients.clear();
    }
}

pub(crate) fn compile_graph(
    textures: &[TextureNode],
    passes: &[PassNode],
    reads: &[TextureHandle],
    scratch: &mut CompileScratch,
    out: &mut Schedule,
) -> Result<(), CompileError> {
    out.clear();
    if passes.is_empty() {
        return Ok(());
    }
    let declared_graph = DeclaredGraph {
        textures,
        passes,
        reads,
    };
    declared_graph.check_handles()?;
    scratch.link_passes(declared_graph)?;
    scratch.cull_passes(declared_graph);
    scratch.note_touches(declared_graph);
    scratch.schedule_passes(declared_graph, out);
    scratch.place_transients(declared_graph, out);
    Ok(())
}

/// A graph as it was declared.
#[derive(Clone, Copy)]
struct DeclaredGraph<'a> {
    textures: &'a [TextureNode],
    passes: &'a [PassNode],
    reads: &'a [TextureHandle],
}

impl<'a> DeclaredGraph<'a> {
    /// The textures `pass` reads.
    fn reads(self, pass: &PassNode) -> &'a [TextureHandle] {
        &self.reads[pass.reads.clone()]
    }

    /// The textures `pass` reads, then those it writes.
    fn touches(self, pass: &'a PassNode) -> impl Iterator<Item = TextureHandle> + 'a {
        let writes = pass.color_writes.iter().map(|write| write.target);
        self.reads(pass).iter().copied().chain(writes)
    }

    fn is_transient(self, slot: usize) -> bool {
        matches!(self.textures[slot].kind, TextureBacking::Transient(_))
    }

    fn check_handles(self) -> Result<(), CompileError> {
        (self.passes.iter().flat_map(|pass| self.touches(pass)))
            .find(|texture| texture.0 as usize >= self.textures.len())
            .map_or(Ok(()), |texture| Err(CompileError::InvalidTexture(texture)))
    }
}

impl CompileScratch {
    /// Builds the edges from each pass to those before it whose texture it reads or writes over, in
    /// declaration order: every predecessor's index is below the pass's own.
    fn link_passes(&mut self, declared_graph: DeclaredGraph<'_>) -> Result<(), CompileError> {
        self.last_writer.clear();
        self.last_writer.resize(declared_graph.textures.len(), None);
        self.pred_edges.clear();
        self.pred_ranges.clear();
        for (pass_idx, pass) in declared_graph.passes.iter().enumerate() {
            let edge_start = self.pred_edges.len();
            for &read in declared_graph.reads(pass) {
                if pass.color_writes.iter().any(|write| write.target == read) {
                    return Err(CompileError::CycleDetected);
                }
                let slot = read.0 as usize;
                if let Some(writer) = self.last_writer[slot] {
                    self.add_predecessor(writer, edge_start);
                } else if declared_graph.is_transient(slot) {
                    return Err(CompileError::UnwrittenTransient(read));
                }
            }
            for write in &pass.color_writes {
                let before = self.last_writer[write.target.0 as usize].replace(pass_idx);
                if let Some(writer) = before.filter(|&writer| writer != pass_idx) {
                    self.add_predecessor(writer, edge_start);
                }
            }
            self.pred_ranges.push(edge_start..self.pred_edges.len());
        }
        Ok(())
    }

    /// Adds `pred` to the edges of the pass whose edges begin at `edge_start`, once.
    fn add_predecessor(&mut self, pred: usize, edge_start: usize) {
        if !self.pred_edges[edge_start..].contains(&pred) {
            self.pred_edges.push(pred);
        }
    }

    /// Marks the passes an exported texture depends on, in one walk from the last pass back.
    fn cull_passes(&mut self, declared_graph: DeclaredGraph<'_>) {
        self.live_pass.clear();
        self.live_pass.resize(declared_graph.passes.len(), false);
        for (texture, writer) in declared_graph.textures.iter().zip(&self.last_writer) {
            if matches!(texture.kind, TextureBacking::Imported { exported: true })
                && let Some(writer) = *writer
            {
                self.live_pass[writer] = true;
            }
        }
        for pass_idx in (0..declared_graph.passes.len()).rev() {
            if self.live_pass[pass_idx] {
                let range = self.pred_ranges[pass_idx].clone();
                for &pred in &self.pred_edges[range] {
                    self.live_pass[pred] = true;
                }
            }
        }
    }

    /// Notes the first and the last step that touches each texture. The passes that are left run in
    /// declaration order: replay encodes passes in the order the lowering declared them, and
    /// liveness, aliasing and the load and store operations hold for that order.
    fn note_touches(&mut self, declared_graph: DeclaredGraph<'_>) {
        for touched in [&mut self.first_touch_step, &mut self.last_touch_step] {
            touched.clear();
            touched.resize(declared_graph.textures.len(), None);
        }
        let live = (declared_graph.passes.iter().zip(&self.live_pass)).filter(|(_, live)| **live);
        for (step, (pass, _)) in live.enumerate() {
            for texture in declared_graph.touches(pass) {
                let slot = texture.0 as usize;
                self.first_touch_step[slot].get_or_insert(step);
                self.last_touch_step[slot] = Some(step);
            }
        }
    }

    /// Schedules the passes that are left, each with what its attachments load and store.
    fn schedule_passes(&mut self, declared_graph: DeclaredGraph<'_>, out: &mut Schedule) {
        self.has_initialized.clear();
        self.has_initialized
            .resize(declared_graph.textures.len(), false);
        for (pass_idx, pass) in declared_graph.passes.iter().enumerate() {
            if !self.live_pass[pass_idx] {
                continue;
            }
            let step = out.passes.len();
            let color_attachments = (pass.color_writes.iter())
                .map(|write| {
                    let slot = write.target.0 as usize;
                    let has_content = std::mem::replace(&mut self.has_initialized[slot], true)
                        || !declared_graph.is_transient(slot);
                    let load = match write.clear_color {
                        Some(color) => wgpu::LoadOp::Clear(color),
                        None if has_content => wgpu::LoadOp::Load,
                        None => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    };
                    let is_exported = matches!(
                        declared_graph.textures[slot].kind,
                        TextureBacking::Imported { exported: true }
                    );
                    let is_needed_later =
                        self.last_touch_step[slot].is_some_and(|last| last > step);
                    CompiledColorAttachment {
                        target: write.target,
                        load,
                        store: if is_exported || is_needed_later {
                            wgpu::StoreOp::Store
                        } else {
                            wgpu::StoreOp::Discard
                        },
                    }
                })
                .collect::<SmallVec<_>>();
            out.passes.push(CompiledPass {
                id: PassId(pass_idx as u32),
                label: pass.label,
                kind: pass.kind,
                color_attachments,
            });
        }
    }

    /// Places each transient texture in a physical one of its description that is free from its first
    /// step on, a new one where none is.
    fn place_transients(&mut self, declared_graph: DeclaredGraph<'_>, out: &mut Schedule) {
        for (texture, (first, last)) in
            (self.first_touch_step.iter().zip(&self.last_touch_step)).enumerate()
        {
            if let (true, Some(first_step), Some(last_step)) =
                (declared_graph.is_transient(texture), *first, *last)
            {
                out.transients.push(LivenessInterval {
                    texture: TextureHandle(texture as u32),
                    first_step,
                    last_step,
                    physical_slot: usize::MAX,
                });
            }
        }
        out.transients
            .sort_unstable_by_key(|interval| interval.first_step);
        self.physical_slots.clear();
        for interval in &mut out.transients {
            let kind = declared_graph.textures[interval.texture.0 as usize].kind;
            let TextureBacking::Transient(desc) = kind else {
                unreachable!("BUG: only transient textures enter out.transients");
            };
            let free = (self.physical_slots.iter())
                .position(|(held, busy_until)| *held == desc && *busy_until < interval.first_step);
            interval.physical_slot = free.unwrap_or(self.physical_slots.len());
            if free.is_none() {
                self.physical_slots.push((desc, interval.last_step));
            }
            self.physical_slots[interval.physical_slot].1 = interval.last_step;
        }
    }
}
