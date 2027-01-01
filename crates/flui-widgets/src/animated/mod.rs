//! Implicitly-animated widgets.
//!
//! Each widget here animates a visual property *implicitly*: you rebuild it with
//! a new target value and it animates from the old value to the new one, with no
//! explicit `Animation` to manage. Owning motion retains values and velocities
//! across reconfiguration; inner builders observe its published samples.
//!
//! Drive them deterministically by wrapping the subtree in a
//! `flui_view::environment::AnimationRegistryScope` over a binding's
//! [`AnimationRegistry`](flui_animation::AnimationRegistry); without a scope, newly admitted motion
//! settles synchronously.

mod animated;
mod animated_align;
mod animated_backdrop_blur;
mod animated_blur;
mod animated_clip;
mod animated_container;
pub(crate) mod animated_decorated_box;
mod animated_lerp;
pub(crate) mod animated_mesh_gradient;
mod animated_opacity;
mod animated_padding;
mod animated_positioned;
mod animated_rotation;
mod animated_scale;
mod animated_size;
mod animated_slide;
mod color_motion;
pub(crate) mod implicitly_animated;
mod logical_length;
mod property_motion;
mod repeating_motion;
mod sent_motion;
mod ticker_mode;
mod tracked_motion;

pub use animated::{Animated, AnimatedState};
pub use animated_align::{AnimatedAlign, AnimatedAlignState};
pub use animated_backdrop_blur::{AnimatedBackdropBlur, AnimatedBackdropBlurState};
pub use animated_blur::{AnimatedBlur, AnimatedBlurState};
pub use animated_clip::{
    AnimatedClip, AnimatedClipRRect, AnimatedClipRSuperellipse, AnimatedClipState,
};
pub use animated_container::{AnimatedContainer, AnimatedContainerState};
pub use animated_decorated_box::{AnimatedDecoratedBox, AnimatedDecoratedBoxState};
pub use animated_lerp::{AnimatedLerp, AnimatedLerpState};
pub use animated_mesh_gradient::{AnimatedMeshGradient, AnimatedMeshGradientState};
pub use animated_opacity::{AnimatedOpacity, AnimatedOpacityState};
pub use animated_padding::{AnimatedPadding, AnimatedPaddingState};
pub use animated_positioned::{AnimatedPositioned, AnimatedPositionedState};
pub use animated_rotation::{AnimatedRotation, AnimatedRotationState, RotationPath};
pub use animated_scale::{AnimatedScale, AnimatedScaleState};
pub use animated_size::{AnimatedSize, AnimatedSizeState};
pub use animated_slide::{AnimatedSlide, AnimatedSlideState};
pub use color_motion::{ColorMotion, MotionScope};
pub use implicitly_animated::MotionBuilder;
pub use repeating_motion::{RepeatingMotion, RepeatingPhase};
pub use ticker_mode::{TickerMode, TickerModeState};
