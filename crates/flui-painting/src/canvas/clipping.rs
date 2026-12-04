//! Canvas clipping: `clip_rect` / `clip_rrect` / `clip_rsuperellipse` /
//! `clip_path` intersect with a hard edge, and each `_with` form takes the
//! `ClipOp` and the `Clip` behaviour explicitly.
//!
//! Every enabled clip records one `DrawOp::Clip*`; the engine restores
//! its clip stack when it replays the matching `Restore` command.

use crate::paint::{Clip, ClipOp, Path};
use flui_foundation::geometry::{RRect, RSuperellipse, Rect};

use super::Canvas;
use crate::display_list::DrawOp;

impl Canvas {
    /// Clips to a rectangle (intersect, hard edge).
    pub fn clip_rect(&mut self, rect: Rect<f64>) {
        self.clip_rect_with(rect, ClipOp::default(), Clip::default());
    }

    /// Clips to a rounded rectangle (intersect, hard edge).
    pub fn clip_rrect(&mut self, rrect: RRect) {
        self.clip_rrect_with(rrect, ClipOp::default(), Clip::default());
    }

    /// Clips to a rounded superellipse (intersect, hard edge).
    ///
    /// The command carries the squircle itself; the engine evaluates it as a
    /// signed distance field rather than approximating it with an rrect.
    pub fn clip_rsuperellipse(&mut self, rsuperellipse: RSuperellipse) {
        self.clip_rsuperellipse_with(rsuperellipse, ClipOp::default(), Clip::default());
    }

    /// Clips to a path (intersect, hard edge).
    pub fn clip_path(&mut self, path: &Path) {
        self.clip_path_with(path, ClipOp::default(), Clip::default());
    }

    /// Clips to a rectangle with an explicit operation and behaviour.
    pub fn clip_rect_with(&mut self, rect: Rect<f64>, clip_op: ClipOp, clip_behavior: Clip) {
        self.push_clip(clip_behavior, || DrawOp::ClipRect {
            rect,
            clip_op,
            clip_behavior,
        });
    }

    /// Clips to a rounded rectangle with an explicit operation and behaviour.
    pub fn clip_rrect_with(&mut self, rrect: RRect, clip_op: ClipOp, clip_behavior: Clip) {
        if clip_behavior == Clip::None {
            return;
        }
        self.record_with(rrect, |rrect| DrawOp::ClipRRect {
            rrect,
            clip_op,
            clip_behavior,
        });
    }

    /// Clips to a rounded superellipse with an explicit operation and
    /// behaviour.
    pub fn clip_rsuperellipse_with(
        &mut self,
        rsuperellipse: RSuperellipse,
        clip_op: ClipOp,
        clip_behavior: Clip,
    ) {
        if clip_behavior == Clip::None {
            return;
        }
        self.record_with(rsuperellipse, |rsuperellipse| DrawOp::ClipRSuperellipse {
            rsuperellipse,
            clip_op,
            clip_behavior,
        });
    }

    /// Clips to a path with an explicit operation and behaviour.
    pub fn clip_path_with(&mut self, path: &Path, clip_op: ClipOp, clip_behavior: Clip) {
        if clip_behavior == Clip::None {
            return;
        }
        self.record_with(path.clone(), |path| DrawOp::ClipPath {
            path,
            clip_op,
            clip_behavior,
        });
    }

    /// `Clip::None` has no effect, so it contributes no command.
    fn push_clip(&mut self, clip_behavior: Clip, op: impl FnOnce() -> DrawOp) {
        if clip_behavior == Clip::None {
            return;
        }
        self.record(op());
    }
}
