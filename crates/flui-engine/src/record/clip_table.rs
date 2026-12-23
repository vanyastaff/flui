//! Per-segment deduplicated SDF clip table for instanced GPU primitives.
//!
//! Instead of repeating 96 bytes of clip bounds, radii, inverse transform, and
//! mode flags on every instance, each segment interns active SDF clips into a
//! small uniform table (`MAX_SEGMENT_CLIPS = 64`, 6 144 bytes). Slot `0` is
//! always [`GpuClipEntry::NONE`], so unclipped segments bind one shared static
//! uniform buffer with zero GPU uploads or bind-group allocations.

use bytemuck::{Pod, Zeroable};

use crate::record::state_stack::ResolvedClip;

/// Maximum number of distinct SDF clip entries in one segment's uniform table
/// (slot 0 reserved for `NONE`). 64 * 96 B = 6 144 B, well under the 16 KiB
/// WebGPU/WebGL2 uniform binding floor.
pub(crate) const MAX_SEGMENT_CLIPS: usize = 64;

/// Total padded byte size of the fixed-length WGSL `array<ClipEntry, 64>`.
pub(crate) const CLIP_TABLE_UNIFORM_BYTES: u64 =
    (MAX_SEGMENT_CLIPS * std::mem::size_of::<GpuClipEntry>()) as u64;

const _: () =
    assert!(CLIP_TABLE_UNIFORM_BYTES == crate::resources::uniform_pool::CLIP_TABLE_UNIFORM_BYTES);

/// One deduplicated SDF clip entry in a segment's GPU clip table.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable, PartialEq)]
pub(crate) struct GpuClipEntry {
    /// `[x, y, width, height]` of the clip rounded rect in clip-local space.
    pub bounds: [f32; 4],
    /// Horizontal semi-axes `[tl, tr, br, bl]` of the clip.
    pub radii: [f32; 4],
    /// Vertical semi-axes `[tl, tr, br, bl]` of the clip.
    pub radii_y: [f32; 4],
    /// Device-to-clip-local 2x2 linear part `[a, b, c, d]`, columns first.
    pub device_to_local: [f32; 4],
    /// Device-to-clip-local translation `[tx, ty, 0, 0]`.
    pub local_origin: [f32; 4],
    /// `[kind, 0, hard_edge, 0]`: kind 0=none, 1=rrect, 2=rsuperellipse, 3=elliptical rrect.
    pub kind: [u32; 4],
}

impl GpuClipEntry {
    /// Sentinel entry at slot 0: no active SDF clip.
    pub(crate) const NONE: Self = Self {
        bounds: [0.0; 4],
        radii: [0.0; 4],
        radii_y: [0.0; 4],
        device_to_local: [1.0, 0.0, 0.0, 1.0],
        local_origin: [0.0; 4],
        kind: [0; 4],
    };

    /// Converts a recorded [`ResolvedClip`] into a GPU table entry.
    #[inline]
    pub(crate) const fn from_resolved(clip: ResolvedClip) -> Self {
        Self {
            bounds: [clip.rrect[0], clip.rrect[1], clip.rrect[2], clip.rrect[3]],
            radii: [clip.rrect[4], clip.rrect[5], clip.rrect[6], clip.rrect[7]],
            radii_y: clip.radii_y,
            device_to_local: [
                clip.device_to_local[0],
                clip.device_to_local[1],
                clip.device_to_local[2],
                clip.device_to_local[3],
            ],
            local_origin: [clip.device_to_local[4], clip.device_to_local[5], 0.0, 0.0],
            kind: [clip.kind[0], 0, clip.kind[2], 0],
        }
    }
}

/// Per-segment deduplicated table of [`GpuClipEntry`] values.
///
/// Unclipped segments leave `entries` empty (no heap allocation); slot `0` is
/// implicitly [`GpuClipEntry::NONE`]. On the first non-empty clip, slot `0` is
/// populated with `NONE` and the clip is stored at slot `1`.
#[derive(Debug, Default, Clone)]
pub(crate) struct ClipTable {
    entries: Vec<GpuClipEntry>,
}

impl ClipTable {
    /// Interns `clip` and returns its table slot index (`0..MAX_SEGMENT_CLIPS`),
    /// or `None` when the table is full and the caller must seal the segment.
    #[inline]
    pub(crate) fn intern(&mut self, clip: ResolvedClip) -> Option<u32> {
        if clip.kind[0] == 0 {
            return Some(0);
        }
        self.intern_entry(GpuClipEntry::from_resolved(clip))
    }

    /// Interns an already-converted [`GpuClipEntry`], returning its slot index
    /// or `None` when the table is full.
    #[inline]
    pub(crate) fn intern_entry(&mut self, entry: GpuClipEntry) -> Option<u32> {
        if entry.kind[0] == 0 {
            return Some(0);
        }
        if let Some(slot) = self.slot_of(&entry) {
            return Some(slot as u32);
        }
        if self.entries.is_empty() {
            self.entries.push(GpuClipEntry::NONE);
        }
        if self.entries.len() >= MAX_SEGMENT_CLIPS {
            return None;
        }
        let idx = self.entries.len() as u32;
        self.entries.push(entry);
        Some(idx)
    }

    /// The slot that holds `entry`, tried newest first: draws under one clip
    /// follow each other. The rows of a list clip to one shape at places of
    /// their own, so the place is compared before the rest of an entry.
    #[inline]
    fn slot_of(&self, entry: &GpuClipEntry) -> Option<usize> {
        self.entries
            .iter()
            .rposition(|held| held.local_origin == entry.local_origin && held == entry)
    }

    /// Whether `clip` is already interned or can be inserted without sealing the segment.
    #[inline]
    pub(crate) fn can_intern(&self, clip: ResolvedClip) -> bool {
        if clip.kind[0] == 0 {
            return true;
        }
        self.slot_of(&GpuClipEntry::from_resolved(clip)).is_some()
            || self.entries.len().max(1) < MAX_SEGMENT_CLIPS
    }

    /// Whether `additional` distinct non-NONE entries are guaranteed to fit
    /// without overflowing [`MAX_SEGMENT_CLIPS`].
    #[inline]
    pub(crate) fn has_room_for(&self, additional: usize) -> bool {
        if additional == 0 {
            return true;
        }
        let current = self.entries.len().max(1);
        current + additional <= MAX_SEGMENT_CLIPS
    }

    /// Returns `true` when every entry is the implicit unclipped slot 0.
    #[inline]
    pub(crate) fn is_unclipped_only(&self) -> bool {
        self.entries.len() <= 1
    }

    /// Live byte prefix to upload into the uniform buffer (empty when
    /// unclipped-only).
    #[inline]
    pub(crate) fn as_bytes(&self) -> &[u8] {
        bytemuck::cast_slice(&self.entries)
    }

    /// Clears all entries while retaining heap capacity for warm frames.
    #[inline]
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of entries currently stored in this clip table.
    #[inline]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// Truncates the clip table back to `len` entries on rollback.
    #[inline]
    pub(crate) fn truncate(&mut self, len: usize) {
        self.entries.truncate(len);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_clip_entry_layout_matches_wgsl() {
        assert_eq!(std::mem::size_of::<GpuClipEntry>(), 96);
        assert_eq!(CLIP_TABLE_UNIFORM_BYTES, 6144);
        assert_eq!(
            std::mem::size_of::<crate::record::instancing::RectInstance>(),
            84
        );
        assert_eq!(
            std::mem::size_of::<crate::record::instancing::CircleInstance>(),
            64
        );
        assert_eq!(
            std::mem::size_of::<crate::record::instancing::GlyphInstance>(),
            80
        );
    }

    #[test]
    fn intern_deduplicates_and_caps_at_max() {
        let mut table = ClipTable::default();
        assert!(table.is_unclipped_only());
        let unclipped = ResolvedClip {
            rrect: [0.0; 8],
            radii_y: [0.0; 4],
            kind: [0; 4],
            device_to_local: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        assert_eq!(table.intern(unclipped), Some(0));
        assert!(table.is_unclipped_only());

        let clip_a = ResolvedClip {
            rrect: [10.0, 20.0, 100.0, 50.0, 4.0, 4.0, 4.0, 4.0],
            radii_y: [4.0; 4],
            kind: [1, 0, 0, 0],
            device_to_local: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        assert_eq!(table.intern(clip_a), Some(1));
        assert_eq!(table.intern(clip_a), Some(1));
        assert!(!table.is_unclipped_only());

        for i in 2..MAX_SEGMENT_CLIPS {
            let clip = ResolvedClip {
                rrect: [i as f32, 0.0, 10.0, 10.0, 2.0, 2.0, 2.0, 2.0],
                radii_y: [2.0; 4],
                kind: [1, 0, 0, 0],
                device_to_local: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            };
            assert_eq!(table.intern(clip), Some(i as u32));
        }

        let overflow = ResolvedClip {
            rrect: [999.0, 0.0, 10.0, 10.0, 2.0, 2.0, 2.0, 2.0],
            radii_y: [2.0; 4],
            kind: [1, 0, 0, 0],
            device_to_local: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        };
        assert_eq!(table.intern(overflow), None);
        assert!(!table.can_intern(overflow));

        assert_eq!(
            table.intern(clip_a),
            Some(1),
            "a full table still finds what it holds"
        );
        assert!(table.can_intern(clip_a));
        assert!(table.can_intern(unclipped));
    }

    #[test]
    fn clips_that_differ_in_one_field_take_slots_of_their_own() {
        let base = ResolvedClip {
            rrect: [10.0, 20.0, 100.0, 50.0, 4.0, 4.0, 4.0, 4.0],
            radii_y: [4.0; 4],
            kind: [1, 0, 0, 0],
            device_to_local: [1.0, 0.0, 0.0, 1.0, -8.0, -16.0],
        };
        let mut clips = vec![base; 6];
        clips[1].rrect[2] = 90.0;
        clips[2].rrect[4] = 6.0;
        clips[3].radii_y[3] = 6.0;
        clips[4].kind[2] = 1;
        clips[5].device_to_local[5] = -17.0;

        let mut table = ClipTable::default();
        for pass in 0..2 {
            for (at, clip) in clips.iter().enumerate() {
                assert_eq!(
                    table.intern(*clip),
                    Some(at as u32 + 1),
                    "clip {at}, pass {pass}"
                );
            }
        }
    }
}
