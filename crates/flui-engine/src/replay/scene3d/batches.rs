//! A scene's mesh instances grouped into batches that each draw with one
//! `draw_indexed` (ADR-0434).
//!
//! Instances that share a mesh, a material binding, a face mode and a kind of
//! surface form one batch, and the batches are laid out in key order: a
//! batch's instances sit contiguous in the scene's instance array, and every
//! batch of one mesh is adjacent, so the shadow pass, which reads the model
//! matrix alone, draws each mesh once over the run of its batches. The
//! batcher's vectors and tables keep their capacity across frames.

use std::ops::Range;

use rustc_hash::FxHashMap;

use super::{bent::DrawnMesh, bindings::MaterialBinding};

/// How the instances of a batch are drawn. Cut-outs are last, so that the batches of a mesh that
/// cast their whole shadow are adjacent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum SurfaceKind {
    /// It covers every pixel it is on.
    Solid,
    /// It writes its depth, and a texel may cover a pixel in part.
    Painted,
    /// It is drawn into the WBOIT targets rather than the colour target, from both sides.
    Translucent,
    /// It is there where its alpha reaches a cutoff (ADR-0583).
    Cutout,
}

/// What instances of one batch share. The derived order is the layout
/// order: mesh first, so a mesh's batches are adjacent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) struct BatchKey {
    pub(super) mesh: DrawnMesh,
    pub(super) kind: SurfaceKind,
    /// The index of the batch's binding in [`InstanceBatcher::materials`].
    pub(super) material: u32,
    /// Back faces drawn; `false` for a translucent batch, which always draws them.
    pub(super) double_sided: bool,
}

struct Batch {
    key: BatchKey,
    /// Instances in the batch.
    count: u32,
    /// The batch's first position in the instance array, once arranged.
    first: u32,
    /// How far from the camera its farthest instance is, where a texel of theirs may be
    /// translucent.
    distance: Option<f32>,
    /// Instances placed so far.
    placed: u32,
}

/// An instance the scene draws no batch for: its mesh is not resident.
const SKIPPED: u32 = u32::MAX;

/// Groups a scene's instances, then gives each its position in the
/// instance array: [`Self::push`] or [`Self::skip`] once per instance in
/// scene order, [`Self::arrange`], then [`Self::position`] of each.
#[derive(Default)]
pub(super) struct InstanceBatcher {
    material_index: FxHashMap<MaterialBinding, u32>,
    materials: Vec<MaterialBinding>,
    batch_index: FxHashMap<BatchKey, u32>,
    batches: Vec<Batch>,
    /// Batch indices in key order.
    order: Vec<u32>,
    /// Each instance's batch, in scene order, or `SKIPPED`.
    instance_batch: Vec<u32>,
    /// Each instance's position in the instance array, in scene order, or `SKIPPED`, once arranged.
    positions: Vec<u32>,
    /// The distance and the index of each instance whose texture may cover a pixel in part.
    textured: Vec<(f32, u32)>,
}

impl InstanceBatcher {
    /// Forgets the previous scene, keeping every capacity.
    pub(super) fn clear(&mut self) {
        self.material_index.clear();
        self.materials.clear();
        self.batch_index.clear();
        self.batches.clear();
        self.order.clear();
        self.instance_batch.clear();
        self.positions.clear();
        self.textured.clear();
    }

    /// The index of `binding` among the scene's distinct material bindings.
    pub(super) fn material(&mut self, binding: MaterialBinding) -> u32 {
        let next = u32::try_from(self.materials.len()).expect(
            "BUG: a scene's materials are bounded by its instance count, far below u32::MAX",
        );
        let index = *self.material_index.entry(binding.clone()).or_insert(next);
        if index == next {
            self.materials.push(binding);
        }
        index
    }

    /// The scene's distinct material bindings, by index.
    pub(super) fn materials(&self) -> &[MaterialBinding] {
        &self.materials
    }

    /// Adds the next instance to the batch of `key`: one at `distance` from the camera, where its
    /// texture may cover a pixel in part.
    pub(super) fn push(&mut self, key: BatchKey, distance: Option<f32>) {
        let next = u32::try_from(self.batches.len())
            .expect("BUG: a scene's batches are bounded by its instance count, far below u32::MAX");
        let index = *self.batch_index.entry(key).or_insert(next);
        if index == next {
            self.batches.push(Batch {
                key,
                count: 0,
                first: 0,
                placed: 0,
                distance: None,
            });
        }
        let batch = &mut self.batches[index as usize];
        batch.count += 1;
        batch.distance = match (batch.distance, distance) {
            (Some(farthest), Some(distance)) => Some(farthest.max(distance)),
            (known, new) => known.or(new),
        };
        if let Some(distance) = distance {
            let instance = u32::try_from(self.instance_batch.len())
                .expect("BUG: a scene's drawn instances fit a buffer, far below u32::MAX");
            self.textured.push((distance, instance));
        }
        self.instance_batch.push(index);
    }

    /// Records that the next instance draws in no batch.
    pub(super) fn skip(&mut self) {
        self.instance_batch.push(SKIPPED);
    }

    /// Orders the batches by key and gives each instance its position: in scene order within its
    /// batch, or from the farthest where its texture may cover a pixel in part. Answers how many
    /// instances the batches hold.
    pub(super) fn arrange(&mut self) -> u32 {
        self.order.clear();
        let count = u32::try_from(self.batches.len())
            .expect("BUG: a scene's batches are bounded by its instance count, far below u32::MAX");
        self.order.extend(0..count);
        let batches = &self.batches;
        self.order
            .sort_unstable_by_key(|&index| batches[index as usize].key);
        let mut next = 0_u32;
        for &index in &self.order {
            let batch = &mut self.batches[index as usize];
            batch.first = next;
            batch.placed = 0;
            next += batch.count;
        }
        self.positions.resize(self.instance_batch.len(), SKIPPED);
        self.textured
            .sort_unstable_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for textured in 0..self.textured.len() {
            self.place(self.textured[textured].1 as usize);
        }
        for instance in 0..self.instance_batch.len() {
            self.place(instance);
        }
        next
    }

    /// Gives instance `instance` the next position of its batch, unless it has one or is skipped.
    fn place(&mut self, instance: usize) {
        let position = &mut self.positions[instance];
        let Some(batch) = self.batches.get_mut(self.instance_batch[instance] as usize) else {
            return;
        };
        if *position == SKIPPED {
            *position = batch.first + batch.placed;
            batch.placed += 1;
        }
    }

    /// The position in the instance array of instance `instance` (its index in scene order), or
    /// `None` for a skipped one, once arranged.
    pub(super) fn position(&self, instance: usize) -> Option<u32> {
        (self.positions.get(instance).copied()).filter(|&position| position != SKIPPED)
    }

    /// The batches in layout order, each with its range of positions and the distance of its
    /// farthest instance, for one whose texture may cover a pixel in part.
    pub(super) fn batches(&self) -> impl Iterator<Item = (BatchKey, Range<u32>, Option<f32>)> + '_ {
        self.order.iter().map(|&index| {
            let batch = &self.batches[index as usize];
            (
                batch.key,
                batch.first..batch.first + batch.count,
                batch.distance,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::{SurfaceKind::*, *};

    fn key(mesh: u64, material: u32, kind: SurfaceKind) -> BatchKey {
        BatchKey {
            mesh: DrawnMesh {
                mesh: NonZeroU64::new(mesh).expect("a test mesh id is non-zero"),
                bent: None,
                is_mirrored: false,
            },
            kind,
            material,
            double_sided: false,
        }
    }

    /// Interleaved instances of two meshes and two kinds of surface land in
    /// contiguous ranges, mesh by mesh, each in scene order within its batch.
    #[test]
    fn interleaved_instances_are_placed_contiguous_per_batch_and_mesh() {
        let mut batcher = InstanceBatcher::default();
        let keys = [
            key(2, 0, Solid),
            key(1, 0, Solid),
            key(2, 0, Translucent),
            key(1, 0, Solid),
            key(2, 0, Solid),
        ];
        for k in keys {
            batcher.push(k, None);
        }
        batcher.skip();
        assert_eq!(batcher.arrange(), 5);
        let positions: Vec<Option<u32>> = (0..6).map(|i| batcher.position(i)).collect();
        assert_eq!(
            positions,
            [Some(2), Some(0), Some(4), Some(1), Some(3), None]
        );
        let batches: Vec<(BatchKey, Range<u32>)> = batcher
            .batches()
            .map(|(key, positions, _)| (key, positions))
            .collect();
        assert_eq!(
            batches,
            [
                (key(1, 0, Solid), 0..2),
                (key(2, 0, Solid), 2..4),
                (key(2, 0, Translucent), 4..5),
            ]
        );
    }

    /// The instances of a batch that a texture may cover in part are placed from the farthest, and
    /// the batch is as far as that one; another batch keeps scene order and has no distance.
    #[test]
    fn textured_instances_are_placed_from_the_farthest_of_their_batch() {
        let mut batcher = InstanceBatcher::default();
        let (plain, textured) = (key(1, 0, Solid), key(2, 1, Solid));
        for (key, distance) in [
            (textured, Some(1.0)),
            (plain, None),
            (textured, Some(3.0)),
            (plain, None),
            (textured, Some(2.0)),
            (textured, Some(3.0)),
        ] {
            batcher.push(key, distance);
        }
        batcher.arrange();
        let positions: Vec<Option<u32>> = (0..6).map(|i| batcher.position(i)).collect();
        assert_eq!(positions, [5, 0, 2, 1, 4, 3].map(Some));
        let batches: Vec<_> = batcher.batches().collect();
        assert_eq!(batches, [(plain, 0..2, None), (textured, 2..6, Some(3.0))]);
    }
}
