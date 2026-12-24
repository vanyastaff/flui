//! The copies of one shape in a run of path batches, brought next to each
//! other so that one draw covers them.
//!
//! A path that keeps its geometry on the GPU is drawn by instance (ADR-0466,
//! ADR-0512), and a draw covers the batches of one shape that follow each
//! other. The rows of a list each draw the same few icons in turn, so no two
//! batches of a shape are neighbours, and a list of a hundred rows with four
//! icons is four hundred draws. A batch that meets none of the batches drawn
//! after the last one of its shape gives the same image drawn right behind that
//! one: the list comes to a draw an icon.
//!
//! A run is reordered in itself: its batches and their instances change places
//! in the stretch of the arenas the run already holds.

use flui_painting::paint::BlendMode;
use rustc_hash::FxHashMap;

use super::{Placed, PlacedBoxes};
use crate::{
    record::command_ir::{DrawRun, DrawSegment, ResidentMeshBatch, ResidentMeshDraw},
    resources::{generation::Generation, recency::EntryId},
};

/// The batches one draw covers.
#[derive(Clone, Copy, Debug)]
struct Group {
    /// The last of its batches so far, in the run.
    last: usize,
    /// The batches placed before the group began: none of them is drawn after
    /// it.
    since: usize,
}

/// The scratch of [`Self::gather`], kept between runs.
#[derive(Debug, Default)]
pub(super) struct CopyOrder {
    boxes: PlacedBoxes,
    groups: Vec<Group>,
    /// The latest group of each shape.
    latest: FxHashMap<(EntryId, Generation), usize>,
    /// The group of each batch of the run.
    group_of: Vec<usize>,
    /// Where the next batch of each group goes in the run.
    next: Vec<usize>,
    batches: Vec<ResidentMeshBatch>,
    instances: Vec<ResidentMeshDraw>,
}

impl CopyOrder {
    /// Brings the copies of a shape in each run of paths of `segment` next to
    /// each other where no batch drawn between them meets the later one, so
    /// the segment draws the same pixels in fewer draws.
    pub(super) fn gather(&mut self, segment: &mut DrawSegment) {
        for at in 0..segment.runs.len() {
            let (DrawRun::ResidentMesh(range) | DrawRun::PathTiles(range)) = &segment.runs[at].kind
            else {
                continue;
            };
            let range = range.clone();
            let batches = &segment.resident_mesh_batches[range.clone()];
            // A mode that changes pixels its shape leaves uncovered reaches out of
            // its box. Nothing in the segment is drawn after one: recording it
            // seals the segment (`DrawBatcher::draw_path`).
            debug_assert!(
                batches
                    .iter()
                    .rev()
                    .skip(1)
                    .all(|batch| batch.pipeline_key.blend_mode() == BlendMode::SrcOver),
                "BUG: a path is recorded after one of another blend mode in its segment"
            );
            if self.repeats_apart(batches) && self.group(segment, range.clone()) {
                self.rewrite(segment, range);
            }
        }
    }

    /// Whether some shape of `batches` is drawn again after another one, and
    /// the instances of the batches follow each other, as those of a recorded
    /// run do.
    fn repeats_apart(&mut self, batches: &[ResidentMeshBatch]) -> bool {
        self.latest.clear();
        let mut stretches = usize::from(!batches.is_empty());
        for pair in batches.windows(2) {
            if pair[0].instances().end != pair[1].instance_start {
                return false;
            }
            stretches += usize::from(!pair[0].draws_with(&pair[1]));
        }
        if stretches < 3 {
            return false;
        }
        self.latest
            .extend(batches.iter().map(|batch| (shape_of(batch), 0)));
        self.latest.len() < stretches
    }

    /// Finds the group of each batch of `range`. Whether one of them joined a
    /// group that was not the last.
    fn group(&mut self, segment: &DrawSegment, range: std::ops::Range<usize>) -> bool {
        self.boxes.clear();
        self.groups.clear();
        self.latest.clear();
        self.group_of.clear();
        let mut moved = false;
        for index in range {
            let batch = &segment.resident_mesh_batches[index];
            // Where the draw may write: the kind of the run asks for no more
            // than its batches do.
            let ink = segment.ink_of(&batch.geometry.run(index..index + 1));
            let joined = self.latest.get(&shape_of(batch)).copied().filter(|&at| {
                let group = self.groups[at];
                segment.resident_mesh_batches[group.last].draws_with(batch)
                    && self.boxes.apart_since(group.since, at, ink)
            });
            let place = joined.unwrap_or(self.groups.len());
            if joined.is_some() {
                moved |= place + 1 < self.groups.len();
                self.groups[place].last = index;
            } else {
                self.groups.push(Group {
                    last: index,
                    since: self.boxes.len(),
                });
                self.latest.insert(shape_of(batch), place);
            }
            self.group_of.push(place);
            self.boxes.place(Placed { ink, place });
        }
        moved
    }

    /// Writes the batches of `range` and their instances back, one group after
    /// another, those of a group in the order they were recorded in.
    fn rewrite(&mut self, segment: &mut DrawSegment, range: std::ops::Range<usize>) {
        self.next.clear();
        self.next.resize(self.groups.len(), 0);
        for &group in &self.group_of {
            self.next[group] += 1;
        }
        let mut start = 0;
        for next in &mut self.next {
            start += std::mem::replace(next, start);
        }
        self.batches.clear();
        self.batches
            .extend_from_slice(&segment.resident_mesh_batches[range.clone()]);
        let batches = &mut segment.resident_mesh_batches[range];
        let first = self.batches[0].instance_start;
        for (batch, &group) in self.batches.iter().zip(&self.group_of) {
            batches[self.next[group]] = batch.clone();
            self.next[group] += 1;
        }
        self.instances.clear();
        let mut instance_start = first;
        for batch in batches {
            let held = batch.instances();
            self.instances.extend_from_slice(
                &segment.resident_mesh_instances[held.start as usize..held.end as usize],
            );
            batch.instance_start = instance_start;
            instance_start += batch.instance_count;
        }
        segment.resident_mesh_instances[first as usize..instance_start as usize]
            .copy_from_slice(&self.instances);
    }
}

const fn shape_of(batch: &ResidentMeshBatch) -> (EntryId, Generation) {
    (batch.slot, batch.generation)
}

#[cfg(test)]
mod tests {
    use super::{BlendMode, CopyOrder};
    use crate::{
        device::samples::SingleCoverage,
        record::{
            clip_chain::ClipChain,
            clip_slot::ClipSlot,
            command_ir::{
                DrawSegment, PathFill, PathGeometry, ResidentMeshBatch, ResidentMeshDraw,
                ScissorRect,
            },
        },
        resources::{generation::GenerationMint, recency::RecencyList},
        shaders::keys::PipelineKey,
        tests::support::Numbers,
    };

    /// One copy of a unit square: which shape it is, the whole pixels
    /// `[x, y, width, height]` it covers and the scissor it is under.
    #[derive(Clone, Copy, Debug)]
    struct Copy {
        shape: usize,
        area: [u16; 4],
        scissor: ScissorRect,
    }

    impl Copy {
        fn meets(self, other: Self) -> bool {
            let ([x, y, w, h], [ox, oy, ow, oh]) = (self.area, other.area);
            x < ox + ow && ox < x + w && y < oy + oh && oy < y + h
        }
    }

    /// A segment that draws `copies`, the place of each as its colour's red.
    fn recorded(copies: &[Copy], geometry: PathGeometry) -> DrawSegment {
        let mut entries = RecencyList::new();
        let slots: Vec<_> = (0..=copies.iter().map(|copy| copy.shape).max().unwrap_or(0))
            .map(|_| entries.push_newest(()))
            .collect();
        let generation = GenerationMint::default().next().expect("a fresh mint");
        let mut segment = DrawSegment::new();
        for (place, copy) in copies.iter().enumerate() {
            let [x, y, width, height] = copy.area.map(f32::from);
            let instance_start = segment.resident_mesh_instances.len() as u32;
            segment.resident_mesh_instances.push(
                &mut segment.budget,
                ResidentMeshDraw {
                    affine: [width, 0.0, 0.0, height, x, y],
                    color: [place as f32, 0.0, 0.0, 1.0],
                },
            );
            segment.push_resident_mesh_batch(
                ResidentMeshBatch {
                    slot: slots[copy.shape],
                    generation,
                    geometry,
                    fill: PathFill::Color,
                    mesh_bounds: [0.0, 0.0, 1.0, 1.0],
                    pipeline_key: PipelineKey::with_blend(BlendMode::SrcOver),
                    scissor: copy.scissor,
                    clip: ClipSlot::NONE,
                    instance_start,
                    instance_count: 1,
                    single_coverage: SingleCoverage::NotNeeded,
                },
                &ClipChain::default(),
                None,
            );
        }
        segment
    }

    /// The places `segment` draws, in the order it does, each checked to be
    /// drawn as the shape and under the scissor it was recorded with.
    fn drawn(segment: &DrawSegment, recorded: &DrawSegment) -> Vec<usize> {
        let mut places = Vec::new();
        for batch in &segment.resident_mesh_batches {
            for instance in segment.mesh_instances(batch) {
                let place = instance.color[0] as usize;
                let was = recorded
                    .resident_mesh_batches
                    .iter()
                    .find(|was| was.instances().contains(&(place as u32)))
                    .expect("every place was recorded");
                assert!(batch.draws_with(was), "copy {place} is drawn as another");
                assert_eq!(*instance, recorded.resident_mesh_instances[place]);
                places.push(place);
            }
        }
        places
    }

    fn draws(segment: &DrawSegment) -> usize {
        let batches = &segment.resident_mesh_batches;
        batches.chunk_by(ResidentMeshBatch::runs_on_into).count()
    }

    /// Whatever the shapes and the boxes, each copy is drawn once, as what it
    /// was recorded as, and two that share a pixel keep their order.
    #[test]
    fn copies_that_meet_keep_their_order() {
        let mut numbers = Numbers::new(0x9E37_79B9_7F4A_7C15);
        let mut below = |bound: u16| numbers.below(u32::from(bound)) as u16;
        let mut saved = 0;
        for side in [24, 64, 256, 1024] {
            for round in 0..16 {
                let copies: Vec<Copy> = (0..160)
                    .map(|_| Copy {
                        shape: usize::from(below(5)),
                        area: [below(side), below(side), 1 + below(16), 1 + below(16)],
                        scissor: None,
                    })
                    .collect();
                let geometry = [PathGeometry::Tiles, PathGeometry::Mesh][round % 2];
                let before = recorded(&copies, geometry);
                let mut segment = recorded(&copies, geometry);
                CopyOrder::default().gather(&mut segment);
                let order = drawn(&segment, &before);
                let mut once = order.clone();
                once.sort_unstable();
                assert_eq!(once, (0..copies.len()).collect::<Vec<_>>());
                for (at, &first) in order.iter().enumerate() {
                    for &second in &order[at + 1..] {
                        assert!(
                            first < second || !copies[first].meets(copies[second]),
                            "{second} was recorded before {first}, which it meets"
                        );
                    }
                }
                assert!(draws(&segment) <= draws(&before));
                saved += draws(&before) - draws(&segment);
            }
        }
        assert!(saved > 1000, "no copies were gathered: {saved}");
    }

    /// Rows that each draw the same four icons come to a draw an icon, and a
    /// copy under another scissor to one of its own.
    #[test]
    fn rows_of_the_same_icons_are_a_draw_an_icon() {
        let mut copies: Vec<Copy> = (0..400)
            .map(|at| Copy {
                shape: at % 4,
                area: [(at % 4) as u16 * 40, (at / 4) as u16 * 30, 24, 24],
                scissor: None,
            })
            .collect();
        let mut segment = recorded(&copies, PathGeometry::Tiles);
        assert_eq!(draws(&segment), 400);
        CopyOrder::default().gather(&mut segment);
        assert_eq!(draws(&segment), 4);

        copies[200].scissor = Some(crate::pixel_space::RootRect::new(0, 1500, 500, 24));
        let before = recorded(&copies, PathGeometry::Tiles);
        let mut segment = recorded(&copies, PathGeometry::Tiles);
        CopyOrder::default().gather(&mut segment);
        drawn(&segment, &before);
        assert_eq!(draws(&segment), 6);
    }

    /// The instances a run holds lie where they lay: a run recorded after it
    /// draws what it did.
    #[test]
    fn a_gathered_run_leaves_the_others_alone() {
        let copy = |shape, x| Copy {
            shape,
            area: [x, 0, 8, 8],
            scissor: None,
        };
        let copies = [copy(0, 0), copy(1, 20), copy(0, 40), copy(1, 60)];
        let mut segment = recorded(&copies, PathGeometry::Tiles);
        let mesh = recorded(&copies, PathGeometry::Mesh);
        for batch in &mesh.resident_mesh_batches {
            let instance_start = segment.resident_mesh_instances.len() as u32;
            segment
                .resident_mesh_instances
                .push(&mut segment.budget, mesh.mesh_instances(batch)[0]);
            segment.push_resident_mesh_batch(
                ResidentMeshBatch {
                    instance_start,
                    ..batch.clone()
                },
                &ClipChain::default(),
                None,
            );
        }
        assert_eq!(segment.runs.len(), 2);
        CopyOrder::default().gather(&mut segment);
        let places: Vec<_> = segment
            .resident_mesh_batches
            .iter()
            .map(|batch| segment.mesh_instances(batch)[0].color[0] as usize)
            .collect();
        assert_eq!(places, [0, 2, 1, 3, 0, 2, 1, 3]);
    }
}
