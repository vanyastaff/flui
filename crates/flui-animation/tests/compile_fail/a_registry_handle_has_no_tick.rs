//! An AnimationRegistry handle has no way to tick; only the driver ticks.

fn main() {
    use std::time::Duration;
    use flui_animation::{MotionClock, AnimationRegistry};

    let handle = AnimationRegistry::new();
    handle.tick_all(&MotionClock::new().frame(Duration::ZERO));
}
