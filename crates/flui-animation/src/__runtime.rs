//! The frame driver's seam (ADR-0382).
//!
//! A presentation's frame driver owns its root registry through a
//! [`AnimationRegistryDriver`]: it ticks the registry once per frame, binds it to the
//! presentation's frame requester and build phase, and closes it with a
//! [`AnimationRegistryRetirement`] when the presentation retires. The tree receives only
//! the [`AnimationRegistry`](crate::AnimationRegistry) handle, which cannot do any of that. The
//! intended users are `flui-runtime`, and tests that drive a registry without
//! a host.
//!
//! [`Underway`], [`Turn`] and [`stage_turn`] are here for `flui-widgets`, which states a run
//! as a motion track (ADR-0439 §2) and hands it to an animation and back.
//!
//! **No semver promise.** Anything here may change or disappear in any
//! release. The module is `#[doc(hidden)]`, and the whole-crate re-exports in
//! `flui-sdk` and the `flui` facade shadow it, so `flui_sdk::animation::__runtime`
//! and `flui::animation::__runtime` do not resolve.

pub use crate::animation_registry::{AnimationRegistryDriver, AnimationRegistryRetirement};
pub use crate::retarget::Reversal;
pub use crate::turn::{Turn, Underway};

use crate::{AnimatedValue, AnimationError, MotionSpec, MotionUpdate, MotionValue};

/// The run of `value` as it was published last.
pub fn underway<T: MotionValue + 'static>(value: &AnimatedValue<T>) -> Underway<'_, T::Vector> {
    value.underway()
}

/// Stages a move of `value` to `target` by `motion` from `turn`, the hand-over of a run something
/// else drew, in place of its own run.
///
/// # Errors
/// As [`MotionUpdate::retarget`], and for a turn that is not finite.
pub fn stage_turn<'owners, T: MotionValue + 'static>(
    update: &mut MotionUpdate<'owners>,
    value: &'owners mut AnimatedValue<T>,
    turn: Turn<T::Vector>,
    target: T,
    motion: MotionSpec,
) -> Result<(), AnimationError> {
    update.take_turn(value, turn, target, motion)
}
