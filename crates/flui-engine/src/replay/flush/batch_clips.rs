//! The clip uniforms the path batches of a segment read, each distinct one
//! written once however many batches share it.

use smallvec::SmallVec;

use crate::{
    device::{
        domain::PreparedCost,
        encoder::{CountedPass, FrameEncoder},
    },
    error::{Error, Result},
    record::{command_ir::ClipUniform, state_stack::ResolvedClip},
    resources::{
        GpuResources,
        uniform_pool::{DynamicUniformBinding, RingBlock},
    },
    shaders::keys::PipelineKey,
};

type UniformBytes = [u8; std::mem::size_of::<ClipUniform>()];

/// The distinct clip uniforms of a segment, in the order its batches first
/// name them.
#[derive(Default)]
struct DistinctClips {
    uniforms: SmallVec<[UniformBytes; 2]>,
    /// The place of each uniform, kept once a scan of them costs more.
    #[expect(
        clippy::disallowed_types,
        reason = "clip uniforms carry bounds, radii and transforms the application authors, so they hash under a per-process random seed"
    )]
    places: Option<std::collections::HashMap<UniformBytes, u32>>,
}

impl DistinctClips {
    /// How many uniforms a lookup scans before it hashes instead.
    const SCANNED: usize = 8;

    fn find(&self, uniform: &UniformBytes) -> Option<u32> {
        if let Some(places) = &self.places {
            return places.get(uniform).copied();
        }
        let place = self.uniforms.iter().position(|held| held == uniform)?;
        u32::try_from(place).ok()
    }

    fn push(&mut self, uniform: UniformBytes) -> Result<u32> {
        let place =
            u32::try_from(self.uniforms.len()).map_err(|_| Error::PreparedResourceLimit {
                resource: "distinct path clips",
                requested: self.uniforms.len().saturating_add(1),
                limit: u32::MAX as usize,
            })?;
        self.uniforms.push(uniform);
        if let Some(places) = &mut self.places {
            places.insert(uniform, place);
        } else if self.uniforms.len() > Self::SCANNED {
            self.places = Some(self.uniforms.iter().copied().zip(0..).collect());
        }
        Ok(place)
    }
}

/// The clip binding of each path batch of a segment, by the batch's index.
pub(super) struct BatchClips {
    bindings: SmallVec<[DynamicUniformBinding; 2]>,
    /// Which of `bindings` each batch reads.
    slots: SmallVec<[u32; 8]>,
}

impl BatchClips {
    /// Writes the clips of `batches` for one flush. `unclipped` is the binding
    /// of no clip at all, made once and shared by every flush after; `layout`
    /// is that of the shape pipelines' clip group.
    ///
    /// Every batch of the flush lands in one submission, so each distinct clip
    /// has a ring offset of its own.
    pub(super) fn prepare(
        batches: impl ExactSizeIterator<Item = (ResolvedClip, PipelineKey)>,
        unclipped: &mut Option<wgpu::BindGroup>,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        resources: &mut GpuResources,
        encoder: &mut FrameEncoder,
    ) -> Result<Self> {
        let no_clip: UniformBytes = bytemuck::cast(ClipUniform::from_resolved(ResolvedClip::NONE));
        let batch_count = batches.len();
        let mut slots = SmallVec::new();
        slots
            .try_reserve_exact(batch_count)
            .map_err(|_| Error::PreparedResourceLimit {
                resource: "path clip slots",
                requested: batch_count,
                limit: usize::MAX,
            })?;
        let mut distinct = DistinctClips::default();
        for (clip, key) in batches {
            let uniform = bytemuck::cast(ClipUniform::from_resolved(clip).for_key(key));
            let slot = if let Some(slot) = distinct.find(&uniform) {
                slot
            } else {
                if uniform != no_clip || unclipped.is_none() {
                    resources.reserve_prepared(PreparedCost::objects(2))?;
                }
                distinct.push(uniform)?
            };
            slots.push(slot);
        }

        let bindings = distinct
            .uniforms
            .iter()
            .map(|uniform| {
                if *uniform == no_clip {
                    let binding = unclipped.get_or_insert_with(|| {
                        encoder.count_bind_group_creations(1);
                        unclipped_bind_group(device, layout, uniform)
                    });
                    DynamicUniformBinding::identity(binding.clone())
                } else {
                    resources.uniform_pool_mut().alloc_block(
                        RingBlock::TessellatedClip,
                        uniform,
                        layout,
                    )
                }
            })
            .collect();
        Ok(Self { bindings, slots })
    }

    /// Binds the clip of `batch` at group 1.
    pub(super) fn bind(&self, batch: usize, pass: &mut CountedPass<'_>) {
        self.bindings[self.slots[batch] as usize].bind(1, pass);
    }

    /// [`Self::bind`], unless `bound`, the slot group 1 holds, is the batch's.
    pub(super) fn bind_after(
        &self,
        bound: &mut Option<u32>,
        batch: usize,
        pass: &mut CountedPass<'_>,
    ) {
        let slot = self.slots[batch];
        if bound.replace(slot) != Some(slot) {
            self.bind(batch, pass);
        }
    }
}

fn unclipped_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    uniform: &UniformBytes,
) -> wgpu::BindGroup {
    use wgpu::util::DeviceExt as _;

    let buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("Unclipped Path Clip Uniform"),
        contents: uniform,
        usage: wgpu::BufferUsages::UNIFORM,
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("Unclipped Path Clip Bind Group"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }],
    })
}
