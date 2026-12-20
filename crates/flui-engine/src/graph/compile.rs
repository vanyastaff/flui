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
    pub(crate) resolve_target: Option<TextureHandle>,
    pub(crate) load: wgpu::LoadOp<wgpu::Color>,
    pub(crate) store: wgpu::StoreOp,
}

/// Synthesized attachment operations for a compiled depth target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CompiledDepthAttachment {
    pub(crate) target: TextureHandle,
    pub(crate) load: wgpu::LoadOp<f32>,
    pub(crate) store: wgpu::StoreOp,
}

/// One scheduled pass, in declaration order, after dead-pass culling.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CompiledPass {
    pub(crate) id: PassId,
    pub(crate) label: &'static str,
    pub(crate) kind: PassKind,
    pub(crate) color_attachments: SmallVec<[CompiledColorAttachment; 2]>,
    pub(crate) depth_attachment: Option<CompiledDepthAttachment>,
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
    scratch: &mut CompileScratch,
    out: &mut Schedule,
) -> Result<(), CompileError> {
    out.clear();
    let tex_count = textures.len();
    let pass_count = passes.len();
    if pass_count == 0 {
        return Ok(());
    }

    for pass in passes {
        for &read_tex in &pass.reads {
            if (read_tex.0 as usize) >= tex_count {
                return Err(CompileError::InvalidTexture(read_tex));
            }
        }
        for cw in &pass.color_writes {
            if (cw.target.0 as usize) >= tex_count {
                return Err(CompileError::InvalidTexture(cw.target));
            }
            if let Some(resolve) = cw.resolve_target
                && (resolve.0 as usize) >= tex_count
            {
                return Err(CompileError::InvalidTexture(resolve));
            }
        }
        if let Some(dw) = pass.depth_write
            && (dw.target.0 as usize) >= tex_count
        {
            return Err(CompileError::InvalidTexture(dw.target));
        }
    }

    scratch.last_writer.clear();
    scratch.last_writer.resize(tex_count, None);
    scratch.pred_edges.clear();
    scratch.pred_ranges.clear();

    let push_pred = |pred: usize, edge_start: usize, pred_edges: &mut Vec<usize>| {
        if !pred_edges[edge_start..].contains(&pred) {
            pred_edges.push(pred);
        }
    };

    // Build RAW (write -> read) and WAW (write -> write) predecessor edges in
    // declaration order; every recorded predecessor index is strictly below `pass_idx`.
    for (pass_idx, pass) in passes.iter().enumerate() {
        let edge_start = scratch.pred_edges.len();
        for &read_tex in &pass.reads {
            if pass
                .color_writes
                .iter()
                .any(|cw| cw.target == read_tex || cw.resolve_target == Some(read_tex))
                || pass.depth_write.is_some_and(|dw| dw.target == read_tex)
            {
                return Err(CompileError::CycleDetected);
            }
            let slot = read_tex.0 as usize;
            if let Some(writer) = scratch.last_writer[slot] {
                push_pred(writer, edge_start, &mut scratch.pred_edges);
            } else if matches!(textures[slot].kind, TextureBacking::Transient(_)) {
                return Err(CompileError::UnwrittenTransient(read_tex));
            }
        }

        let mut record_write = |slot: usize| {
            if let Some(prev_writer) = scratch.last_writer[slot]
                && prev_writer != pass_idx
            {
                push_pred(prev_writer, edge_start, &mut scratch.pred_edges);
            }
            scratch.last_writer[slot] = Some(pass_idx);
        };

        for cw in &pass.color_writes {
            record_write(cw.target.0 as usize);
            if let Some(resolve) = cw.resolve_target {
                record_write(resolve.0 as usize);
            }
        }
        if let Some(dw) = pass.depth_write {
            record_write(dw.target.0 as usize);
        }
        scratch
            .pred_ranges
            .push(edge_start..scratch.pred_edges.len());
    }

    // Backwards dead-pass culling from exported textures in one reverse pass.
    scratch.live_pass.clear();
    scratch.live_pass.resize(pass_count, false);

    for (tex_idx, tex) in textures.iter().enumerate() {
        if matches!(tex.kind, TextureBacking::Imported { exported: true })
            && let Some(writer) = scratch.last_writer[tex_idx]
        {
            scratch.live_pass[writer] = true;
        }
    }

    for pass_idx in (0..pass_count).rev() {
        if scratch.live_pass[pass_idx] {
            let range = scratch.pred_ranges[pass_idx].clone();
            for &pred in &scratch.pred_edges[range] {
                scratch.live_pass[pred] = true;
            }
        }
    }

    // Surviving passes execute in declaration order: replay encodes passes in
    // the order the lowering declared them, and liveness, aliasing and
    // load/store synthesis below hold for that order.
    scratch.first_touch_step.clear();
    scratch.first_touch_step.resize(tex_count, None);
    scratch.last_touch_step.clear();
    scratch.last_touch_step.resize(tex_count, None);

    let mut exec_step = 0usize;
    for (pass_idx, pass) in passes.iter().enumerate() {
        if !scratch.live_pass[pass_idx] {
            continue;
        }
        let mut note_touch = |tex: TextureHandle| {
            let slot = tex.0 as usize;
            if scratch.first_touch_step[slot].is_none() {
                scratch.first_touch_step[slot] = Some(exec_step);
            }
            scratch.last_touch_step[slot] = Some(exec_step);
        };
        for &read_tex in &pass.reads {
            note_touch(read_tex);
        }
        for cw in &pass.color_writes {
            note_touch(cw.target);
            if let Some(resolve) = cw.resolve_target {
                note_touch(resolve);
            }
        }
        if let Some(dw) = pass.depth_write {
            note_touch(dw.target);
        }
        exec_step += 1;
    }

    scratch.has_initialized.clear();
    scratch.has_initialized.resize(tex_count, false);

    for (pass_idx, pass) in passes.iter().enumerate() {
        if !scratch.live_pass[pass_idx] {
            continue;
        }
        let step = out.passes.len();
        let mut color_attachments = SmallVec::new();
        for cw in &pass.color_writes {
            let slot = cw.target.0 as usize;
            let load = if let Some(color) = cw.clear_color {
                wgpu::LoadOp::Clear(color)
            } else if !scratch.has_initialized[slot]
                && matches!(textures[slot].kind, TextureBacking::Transient(_))
            {
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
            } else {
                wgpu::LoadOp::Load
            };
            scratch.has_initialized[slot] = true;

            let store = match textures[slot].kind {
                TextureBacking::Imported { exported: true } => wgpu::StoreOp::Store,
                TextureBacking::Imported { exported: false } | TextureBacking::Transient(_) => {
                    let needed_later =
                        scratch.last_touch_step[slot].is_some_and(|last_touch| last_touch > step);
                    if needed_later {
                        wgpu::StoreOp::Store
                    } else {
                        wgpu::StoreOp::Discard
                    }
                }
            };
            if let Some(resolve) = cw.resolve_target {
                scratch.has_initialized[resolve.0 as usize] = true;
            }
            color_attachments.push(CompiledColorAttachment {
                target: cw.target,
                resolve_target: cw.resolve_target,
                load,
                store,
            });
        }

        let depth_attachment = pass.depth_write.map(|dw| {
            let slot = dw.target.0 as usize;
            let load = if let Some(depth) = dw.clear_depth {
                wgpu::LoadOp::Clear(depth)
            } else if !scratch.has_initialized[slot] {
                wgpu::LoadOp::Clear(1.0)
            } else {
                wgpu::LoadOp::Load
            };
            scratch.has_initialized[slot] = true;
            let needed_later =
                scratch.last_touch_step[slot].is_some_and(|last_touch| last_touch > step);
            let store = match textures[slot].kind {
                TextureBacking::Imported { exported: true } => wgpu::StoreOp::Store,
                _ if needed_later => wgpu::StoreOp::Store,
                _ => wgpu::StoreOp::Discard,
            };
            CompiledDepthAttachment {
                target: dw.target,
                load,
                store,
            }
        });

        out.passes.push(CompiledPass {
            id: PassId(pass_idx as u32),
            label: pass.label,
            kind: pass.kind,
            color_attachments,
            depth_attachment,
        });
    }

    for (tex_idx, tex) in textures.iter().enumerate() {
        if !matches!(tex.kind, TextureBacking::Transient(_)) {
            continue;
        }
        let (Some(first_step), Some(last_step)) = (
            scratch.first_touch_step[tex_idx],
            scratch.last_touch_step[tex_idx],
        ) else {
            continue;
        };
        out.transients.push(LivenessInterval {
            texture: TextureHandle(tex_idx as u32),
            first_step,
            last_step,
            physical_slot: usize::MAX,
        });
    }

    out.transients
        .sort_unstable_by_key(|interval| interval.first_step);
    scratch.physical_slots.clear();
    for interval in &mut out.transients {
        let TextureBacking::Transient(desc) = textures[interval.texture.0 as usize].kind else {
            unreachable!("BUG: only transient textures enter out.transients");
        };
        if let Some((slot_idx, (_, busy_until))) = scratch
            .physical_slots
            .iter_mut()
            .enumerate()
            .find(|(_, (slot_desc, busy_until))| {
                *slot_desc == desc && *busy_until < interval.first_step
            })
        {
            *busy_until = interval.last_step;
            interval.physical_slot = slot_idx;
        } else {
            let slot_idx = scratch.physical_slots.len();
            scratch.physical_slots.push((desc, interval.last_step));
            interval.physical_slot = slot_idx;
        }
    }

    Ok(())
}
