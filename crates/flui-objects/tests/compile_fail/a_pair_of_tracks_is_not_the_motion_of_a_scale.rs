//! A scale is one number, so a track across and one down are not its motion.

use flui_layer::MotionTrack;
use flui_objects::{RenderAnimatedTransform, Scaling};

fn pair(
    scale: RenderAnimatedTransform<Scaling>,
    track: Option<(MotionTrack, MotionTrack)>,
) -> RenderAnimatedTransform<Scaling> {
    scale.with_track(track)
}

fn main() {}
