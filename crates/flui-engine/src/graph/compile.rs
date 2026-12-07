//! Topological sort, dead-pass culling, clear folding, and TBDR load/store synthesis.

use smallvec::SmallVec;

use super::node::{
    PassId, PassKind, PassNode, TextureBacking, TextureHandle, TextureNode, TransientTextureDesc,
};

/// Graph compilation error when pass dependencies form a cycle or invalid edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CompileError {
    /// A virtual texture handle referenced by a pass does not exist in the graph.
    InvalidTexture(TextureHandle),
    /// Pass read/write dependencies contain a cycle.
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

/// One scheduled pass in topological execution order after culling and merging.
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
    last_readers: Vec<SmallVec<[usize; 4]>>,
    edges: Vec<SmallVec<[usize; 4]>>,
    reverse_edges: Vec<SmallVec<[usize; 4]>>,
    in_degree: Vec<u32>,
    live_pass: Vec<bool>,
    folded_clear: Vec<bool>,
    pending_clear: Vec<Option<wgpu::Color>>,
    has_initialized: Vec<bool>,
    last_reader_step: Vec<Option<usize>>,
    last_touch_step: Vec<Option<usize>>,
    first_touch_step: Vec<Option<usize>>,
    queue: Vec<usize>,
    topo_order: Vec<usize>,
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
    for list in &mut scratch.last_readers {
        list.clear();
    }
    scratch.last_readers.resize_with(tex_count, SmallVec::new);
    for list in &mut scratch.edges {
        list.clear();
    }
    scratch.edges.resize_with(pass_count, SmallVec::new);
    for list in &mut scratch.reverse_edges {
        list.clear();
    }
    scratch.reverse_edges.resize_with(pass_count, SmallVec::new);
    scratch.in_degree.clear();
    scratch.in_degree.resize(pass_count, 0);

    let add_edge = |from: usize, to: usize, scratch: &mut CompileScratch| {
        if from != to && !scratch.edges[from].contains(&to) {
            scratch.edges[from].push(to);
            scratch.reverse_edges[to].push(from);
            scratch.in_degree[to] += 1;
        }
    };

    // Build RAW (write -> read), WAR (read -> write), and WAW (write -> write)
    // dependency edges in submission order.
    for (pass_idx, pass) in passes.iter().enumerate() {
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
                if writer == pass_idx {
                    return Err(CompileError::CycleDetected);
                }
                add_edge(writer, pass_idx, scratch);
            }
            if !scratch.last_readers[slot].contains(&pass_idx) {
                scratch.last_readers[slot].push(pass_idx);
            }
        }

        let record_write = |slot: usize, pass_idx: usize, scratch: &mut CompileScratch| {
            if let Some(prev_writer) = scratch.last_writer[slot] {
                add_edge(prev_writer, pass_idx, scratch);
            }
            let readers = std::mem::take(&mut scratch.last_readers[slot]);
            for &reader in &readers {
                add_edge(reader, pass_idx, scratch);
            }
            let mut empty = readers;
            empty.clear();
            scratch.last_readers[slot] = empty;
            scratch.last_writer[slot] = Some(pass_idx);
        };

        for cw in &pass.color_writes {
            record_write(cw.target.0 as usize, pass_idx, scratch);
            if let Some(resolve) = cw.resolve_target {
                record_write(resolve.0 as usize, pass_idx, scratch);
            }
        }
        if let Some(dw) = pass.depth_write {
            record_write(dw.target.0 as usize, pass_idx, scratch);
        }
    }

    // Backwards dead-pass culling from exported textures and side-effecting passes.
    scratch.live_pass.clear();
    scratch.live_pass.resize(pass_count, false);
    scratch.queue.clear();

    for (tex_idx, tex) in textures.iter().enumerate() {
        if matches!(tex.kind, TextureBacking::Imported { exported: true })
            && let Some(writer) = scratch.last_writer[tex_idx]
            && !scratch.live_pass[writer]
        {
            scratch.live_pass[writer] = true;
            scratch.queue.push(writer);
        }
    }
    for (pass_idx, pass) in passes.iter().enumerate() {
        if pass.has_side_effects && !scratch.live_pass[pass_idx] {
            scratch.live_pass[pass_idx] = true;
            scratch.queue.push(pass_idx);
        }
    }

    let mut head = 0;
    while head < scratch.queue.len() {
        let current = scratch.queue[head];
        head += 1;
        for &pred in &scratch.reverse_edges[current] {
            if !scratch.live_pass[pred] {
                scratch.live_pass[pred] = true;
                scratch.queue.push(pred);
            }
        }
    }

    scratch.in_degree.fill(0);
    for from in 0..pass_count {
        if !scratch.live_pass[from] {
            continue;
        }
        for &to in &scratch.edges[from] {
            if scratch.live_pass[to] {
                scratch.in_degree[to] += 1;
            }
        }
    }

    let live_total = scratch.live_pass.iter().filter(|&&live| live).count();
    scratch.queue.clear();
    for (idx, &live) in scratch.live_pass.iter().enumerate() {
        if live && scratch.in_degree[idx] == 0 {
            scratch.queue.push(idx);
        }
    }

    scratch.topo_order.clear();
    let mut cursor = 0;
    while cursor < scratch.queue.len() {
        let node = scratch.queue[cursor];
        cursor += 1;
        scratch.topo_order.push(node);
        for &succ in &scratch.edges[node] {
            if scratch.live_pass[succ] {
                scratch.in_degree[succ] -= 1;
                if scratch.in_degree[succ] == 0 {
                    scratch.queue.push(succ);
                }
            }
        }
    }

    if scratch.topo_order.len() != live_total {
        return Err(CompileError::CycleDetected);
    }

    scratch.folded_clear.clear();
    scratch.folded_clear.resize(pass_count, false);
    scratch.pending_clear.clear();
    scratch.pending_clear.resize(tex_count, None);

    for (pos, &pass_idx) in scratch.topo_order.iter().enumerate() {
        let pass = &passes[pass_idx];
        if pass.kind == PassKind::ClearOnly
            && pass.reads.is_empty()
            && pass.depth_write.is_none()
            && pass.color_writes.len() == 1
            && pass.color_writes[0].resolve_target.is_none()
            && let Some(clear_color) = pass.color_writes[0].clear_color
        {
            let target = pass.color_writes[0].target;
            let mut can_fold = false;
            for &later_idx in &scratch.topo_order[pos + 1..] {
                let later = &passes[later_idx];
                if later.reads.contains(&target) {
                    break;
                }
                if let Some(cw) = later.color_writes.iter().find(|cw| cw.target == target) {
                    if matches!(
                        later.kind,
                        PassKind::Render2d | PassKind::Render3d | PassKind::Filter
                    ) && cw.clear_color.is_none()
                    {
                        can_fold = true;
                    }
                    break;
                }
            }
            if can_fold {
                scratch.folded_clear[pass_idx] = true;
                scratch.pending_clear[target.0 as usize] = Some(clear_color);
            }
        }
    }

    scratch.first_touch_step.clear();
    scratch.first_touch_step.resize(tex_count, None);
    scratch.last_touch_step.clear();
    scratch.last_touch_step.resize(tex_count, None);
    scratch.last_reader_step.clear();
    scratch.last_reader_step.resize(tex_count, None);

    let mut exec_step = 0usize;
    for &pass_idx in &scratch.topo_order {
        if scratch.folded_clear[pass_idx] {
            continue;
        }
        let pass = &passes[pass_idx];
        let mut note_touch = |tex: TextureHandle| {
            let slot = tex.0 as usize;
            if scratch.first_touch_step[slot].is_none() {
                scratch.first_touch_step[slot] = Some(exec_step);
            }
            scratch.last_touch_step[slot] = Some(exec_step);
        };
        for &read_tex in &pass.reads {
            note_touch(read_tex);
            scratch.last_reader_step[read_tex.0 as usize] = Some(exec_step);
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

    let mut step = 0usize;
    for &pass_idx in &scratch.topo_order {
        if scratch.folded_clear[pass_idx] {
            continue;
        }
        let pass = &passes[pass_idx];
        let mut color_attachments = SmallVec::new();
        for cw in &pass.color_writes {
            let slot = cw.target.0 as usize;
            let folded = scratch.pending_clear[slot].take();
            let load = if let Some(color) = cw.clear_color.or(folded) {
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
                    let needed_later = scratch.last_reader_step[slot]
                        .is_some_and(|last_read| last_read > step)
                        || (cw.resolve_target.is_none()
                            && scratch.last_touch_step[slot]
                                .is_some_and(|last_touch| last_touch > step));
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
            let needed_later = scratch.last_reader_step[slot]
                .is_some_and(|last_read| last_read > step)
                || scratch.last_touch_step[slot].is_some_and(|last_touch| last_touch > step);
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
        step += 1;
    }

    for (tex_idx, tex) in textures.iter().enumerate() {
        let TextureBacking::Transient(desc) = tex.kind else {
            continue;
        };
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
        let _ = desc;
    }

    out.transients.sort_by_key(|interval| interval.first_step);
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
