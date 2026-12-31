//! The distinct shapes the draws of a segment are cut by.
//!
//! An instance names its clip by an index into its segment's table instead of
//! carrying the 96 bytes of a [`ClipSlot`]. Entry 0 is always
//! [`ClipSlot::NONE`], so a segment without a clip binds one shared uniform
//! buffer, with no upload and no bind group of its own.

use crate::record::clip_slot::ClipSlot;

/// How many entries a segment's table holds, the first for no clip: 15360
/// bytes, under the 16 KiB every WebGPU and WebGL2 device binds a uniform of.
pub(crate) const MAX_SEGMENT_CLIPS: usize = 160;

/// The bytes of `array<ClipShape, 160>`, which the shaders declare. A binding is
/// that long, and holds as many entries as the segment names.
pub(crate) const CLIP_TABLE_UNIFORM_BYTES: u64 =
    (MAX_SEGMENT_CLIPS * std::mem::size_of::<ClipSlot>()) as u64;

const _: () =
    assert!(CLIP_TABLE_UNIFORM_BYTES == crate::resources::uniform_pool::CLIP_TABLE_UNIFORM_BYTES);

/// The distinct clips of a segment, each held once.
///
/// A segment without a clip leaves `entries` empty, with no allocation. The
/// first clip puts [`ClipSlot::NONE`] at 0 and itself at 1.
#[derive(Debug, Default, Clone)]
pub(crate) struct ClipTable {
    entries: Vec<ClipSlot>,
}

impl ClipTable {
    /// The entry that holds `clip`, or `None` when the table is full and the
    /// caller must seal the segment.
    #[inline]
    pub(crate) fn intern(&mut self, clip: ClipSlot) -> Option<u32> {
        if clip.is_none() {
            return Some(0);
        }
        if let Some(slot) = self.slot_of(&clip) {
            return Some(slot as u32);
        }
        if self.entries.is_empty() {
            self.entries.push(ClipSlot::NONE);
        }
        if self.entries.len() >= MAX_SEGMENT_CLIPS {
            return None;
        }
        let idx = self.entries.len() as u32;
        self.entries.push(clip);
        Some(idx)
    }

    /// The entry that holds `clip`, tried newest first: draws under one clip
    /// follow each other. The rows of a list clip to one shape at places of
    /// their own, so where they stand is compared before the rest.
    #[inline]
    fn slot_of(&self, clip: &ClipSlot) -> Option<usize> {
        self.entries
            .iter()
            .rposition(|held| held.first_sides() == clip.first_sides() && held == clip)
    }

    /// The entry `id`; `None` for no clip.
    pub(crate) fn get(&self, id: u32) -> Option<ClipSlot> {
        self.entries
            .get(id as usize)
            .copied()
            .filter(|clip| !clip.is_none())
    }

    /// Whether an entry is a hard shape ([`ClipSlot::is_hard`]).
    pub(crate) fn holds_a_hard_one(&self) -> bool {
        self.entries.iter().any(ClipSlot::is_hard)
    }

    /// Whether `clip` is already interned or can be inserted without sealing the segment.
    #[inline]
    pub(crate) fn can_intern(&self, clip: ClipSlot) -> bool {
        clip.is_none()
            || self.slot_of(&clip).is_some()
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
    use flui_foundation::geometry::{RRect, RSuperellipse, Radius, Rect};
    use glam::{DMat4, dvec3};

    use super::*;

    #[test]
    fn a_table_is_as_long_as_its_shaders_read() {
        assert_eq!(std::mem::size_of::<ClipSlot>(), 96);
        assert_eq!(CLIP_TABLE_UNIFORM_BYTES, 15_360);
        let entries = format!("const CLIP_ENTRIES: u32 = {MAX_SEGMENT_CLIPS}u;");
        assert!(crate::shaders::RECT_INSTANCED.wgsl().contains(&entries));
        assert_eq!(
            std::mem::size_of::<crate::record::instancing::RectInstance>(),
            84
        );
        assert_eq!(
            std::mem::size_of::<crate::record::glyph_quad::GlyphInstance>(),
            28
        );
    }

    /// A card of 100 by 50 at `(left, 20)`.
    fn card(left: f64, radius: f64) -> ClipSlot {
        let bounds = Rect::from_xywh(left, 20.0, 100.0, 50.0);
        ClipSlot::rrect(
            RRect::from_rect_circular(bounds, radius),
            &DMat4::IDENTITY,
            false,
        )
        .expect("a card has area")
    }

    #[test]
    fn a_table_holds_each_clip_once_until_it_is_full() {
        let mut table = ClipTable::default();
        assert!(table.is_unclipped_only());
        assert_eq!(table.intern(ClipSlot::NONE), Some(0));
        assert!(table.is_unclipped_only());

        let first = card(10.0, 4.0);
        assert_eq!(table.intern(first), Some(1));
        assert_eq!(table.intern(first), Some(1));
        assert!(!table.is_unclipped_only());

        for at in 2..MAX_SEGMENT_CLIPS {
            assert_eq!(table.intern(card(100.0 + at as f64, 2.0)), Some(at as u32));
        }
        let overflow = card(999.0, 2.0);
        assert_eq!(table.intern(overflow), None);
        assert!(!table.can_intern(overflow));

        assert_eq!(
            table.intern(first),
            Some(1),
            "a full table still finds what it holds"
        );
        assert!(table.can_intern(first));
        assert!(table.can_intern(ClipSlot::NONE));
    }

    #[test]
    fn clips_that_differ_in_one_thing_take_entries_of_their_own() {
        let bounds = Rect::from_xywh(10.0, 20.0, 100.0, 50.0);
        let corner = Radius::circular(4.0);
        let rounded = |bounds: Rect<f64>, last: Radius<f64>, transform: DMat4, hard: bool| {
            ClipSlot::rrect(
                RRect::from_rect_and_corners(bounds, corner, corner, corner, last),
                &transform,
                hard,
            )
        };
        let clips = [
            rounded(bounds, corner, DMat4::IDENTITY, false),
            // The same centre, ten narrower.
            rounded(
                Rect::from_xywh(15.0, 20.0, 90.0, 50.0),
                corner,
                DMat4::IDENTITY,
                false,
            ),
            rounded(bounds, Radius::elliptical(6.0, 4.0), DMat4::IDENTITY, false),
            rounded(bounds, Radius::elliptical(4.0, 6.0), DMat4::IDENTITY, false),
            rounded(bounds, corner, DMat4::IDENTITY, true),
            rounded(
                bounds,
                corner,
                DMat4::from_translation(dvec3(0.0, 1.0, 0.0)),
                false,
            ),
            ClipSlot::rsuperellipse(
                RSuperellipse::from_rect_and_corners(bounds, corner, corner, corner, corner),
                &DMat4::IDENTITY,
                false,
            ),
        ]
        .map(|clip| clip.expect("each has a slot"));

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
