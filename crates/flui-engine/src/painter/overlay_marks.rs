//! Per-frame debug overlay mark collection on [`FramePainter`] (ADR-0459 §4).
//!
//! Collects recorded-chunk rectangles (`RECORDED`) and composited offscreen
//! layer bounds (`LAYER_BOUNDS`) in root device pixels while the scene walks.
//! Disarmed (`DebugOverlays::NONE`), every hook returns after one bit test and
//! allocates nothing; warm frames reuse the retained buffers across
//! [`FramePainter::finish_frame`].

use flui_foundation::DebugOverlays;
use flui_foundation::geometry::Rect;
use flui_layer::{DamageRect, Region};
use rustc_hash::FxHashSet;

use super::FramePainter;
use crate::blit::overlay::MAX_OVERLAY_QUADS;

/// Upper bound on recorded-chunk tint marks collected in one frame: half of
/// [`MAX_OVERLAY_QUADS`] less [`Region::MAX`] damage outlines, so total quads
/// across all three flags never exceed [`MAX_OVERLAY_QUADS`].
pub(crate) const MAX_RECORDED_MARKS: usize = (MAX_OVERLAY_QUADS - Region::MAX) / 2;

/// Upper bound on composited offscreen layer-bounds outlines collected in one
/// frame.
pub(crate) const MAX_LAYER_BOUNDS_MARKS: usize = (MAX_OVERLAY_QUADS - Region::MAX) / 2;

const _: () =
    assert!(MAX_RECORDED_MARKS + MAX_LAYER_BOUNDS_MARKS + Region::MAX == MAX_OVERLAY_QUADS);

/// Scratch mark lists collected during one frame's scene walk.
#[derive(Debug, Default)]
pub(crate) struct OverlayMarks {
    overlays: DebugOverlays,
    surface: (u32, u32),
    recorded: Vec<DamageRect>,
    recorded_seen: FxHashSet<[u32; 4]>,
    layer_bounds: Vec<DamageRect>,
    layer_bounds_seen: FxHashSet<[u32; 4]>,
}

impl OverlayMarks {
    /// Arms collection for a frame of `surface` device pixels under `overlays`.
    pub(crate) fn arm(&mut self, overlays: DebugOverlays, surface: (u32, u32)) {
        self.overlays = overlays;
        self.surface = surface;
        self.recorded.clear();
        self.recorded_seen.clear();
        self.layer_bounds.clear();
        self.layer_bounds_seen.clear();
    }

    /// Disarms collection and clears the frame's marks while keeping buffer
    /// capacity for subsequent warm frames.
    pub(crate) fn clear(&mut self) {
        self.overlays = DebugOverlays::NONE;
        self.recorded.clear();
        self.recorded_seen.clear();
        self.layer_bounds.clear();
        self.layer_bounds_seen.clear();
    }

    /// Releases retained scratch capacity under critical memory pressure.
    pub(crate) fn shrink(&mut self) {
        self.recorded.shrink_to_fit();
        self.recorded_seen.shrink_to_fit();
        self.layer_bounds.shrink_to_fit();
        self.layer_bounds_seen.shrink_to_fit();
    }

    #[inline]
    pub(crate) const fn collects_recorded(&self) -> bool {
        self.overlays.contains(DebugOverlays::RECORDED)
    }

    #[inline]
    pub(crate) const fn collects_layer_bounds(&self) -> bool {
        self.overlays.contains(DebugOverlays::LAYER_BOUNDS)
    }

    pub(crate) fn recorded(&self) -> &[DamageRect] {
        &self.recorded
    }

    pub(crate) fn layer_bounds(&self) -> &[DamageRect] {
        &self.layer_bounds
    }

    fn push_recorded(&mut self, rect: Rect<f64>) {
        if self.recorded.len() >= MAX_RECORDED_MARKS {
            return;
        }
        if let Ok(Some(rect)) = DamageRect::try_enclosing(rect, self.surface) {
            let key = [rect.left(), rect.top(), rect.right(), rect.bottom()];
            if self.recorded_seen.insert(key) {
                self.recorded.push(rect);
            }
        }
    }

    fn push_layer_bounds(&mut self, rect: Rect<f64>) {
        if self.layer_bounds.len() >= MAX_LAYER_BOUNDS_MARKS {
            return;
        }
        if let Ok(Some(rect)) = DamageRect::try_enclosing(rect, self.surface) {
            let key = [rect.left(), rect.top(), rect.right(), rect.bottom()];
            if self.layer_bounds_seen.insert(key) {
                self.layer_bounds.push(rect);
            }
        }
    }
}

impl FramePainter {
    /// Arms debug-overlay mark collection for the frame about to record on a
    /// target of `surface` device pixels.
    pub(crate) fn arm_overlay_marks(&mut self, overlays: DebugOverlays, surface: (u32, u32)) {
        self.overlay_marks.arm(overlays, surface);
    }

    /// Drops any marks collected so far on the current frame.
    pub(crate) fn clear_overlay_marks(&mut self) {
        self.overlay_marks.clear();
    }

    /// The debug-overlay marks collected during this frame's walk.
    pub(crate) const fn overlay_marks(&self) -> &OverlayMarks {
        &self.overlay_marks
    }

    /// Records the device-pixel footprint of a chunk recorded this frame rather
    /// than replayed from [`RecordingCache`](crate::record::cache::RecordingCache).
    #[inline]
    pub(crate) fn note_recorded_chunk(&mut self, local: Option<Rect<f64>>) {
        if !self.overlay_marks.collects_recorded() {
            return;
        }
        let bounds = self.left_out_bounds(local);
        if bounds.width() <= 0 || bounds.height() <= 0 {
            return;
        }
        let rect = Rect::from_ltrb(
            f64::from(bounds.left()),
            f64::from(bounds.top()),
            f64::from(bounds.right()),
            f64::from(bounds.bottom()),
        );
        self.overlay_marks.push_recorded(rect);
    }

    /// Records the root device-pixel bounds of an offscreen layer that was
    /// composited rather than elided.
    #[inline]
    pub(crate) fn note_composited_layer_bounds(&mut self, root_bounds: Rect<f64>) {
        if !self.overlay_marks.collects_layer_bounds() {
            return;
        }
        if self.mesh_surfaces.frame_outside().is_some()
            || self.compositor.first_projective_layer().is_some()
        {
            return;
        }
        self.overlay_marks.push_layer_bounds(root_bounds);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_marks_deduplicate_in_constant_time_and_stop_at_cap() {
        let mut marks = OverlayMarks::default();
        marks.arm(DebugOverlays::ALL, (16_384, 16_384));

        // Duplicate rects collapse to one entry.
        for _ in 0..8 {
            marks.push_recorded(Rect::from_xywh(4.0, 8.0, 12.0, 16.0));
            marks.push_layer_bounds(Rect::from_xywh(10.0, 20.0, 30.0, 40.0));
        }
        assert_eq!(marks.recorded().len(), 1);
        assert_eq!(marks.layer_bounds().len(), 1);

        // Pushing past the cap truncates gracefully rather than growing unbounded.
        for i in 0..(MAX_RECORDED_MARKS + 64) {
            let x = f64::from(u32::try_from(i % 4096).expect("fits"));
            let y = f64::from(u32::try_from(i / 4096).expect("fits")) * 4.0;
            marks.push_recorded(Rect::from_xywh(x, y, 2.0, 2.0));
            marks.push_layer_bounds(Rect::from_xywh(x, y + 1.0, 2.0, 2.0));
        }
        assert_eq!(marks.recorded().len(), MAX_RECORDED_MARKS);
        assert_eq!(marks.layer_bounds().len(), MAX_LAYER_BOUNDS_MARKS);
    }
}
