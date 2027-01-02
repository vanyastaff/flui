use std::time::Duration;

use flui::animation::{AnimationController, AnimationRegistry};

fn main() {
    let registry = AnimationRegistry::new();
    let owner = AnimationController::builder(Duration::from_secs(1)).build_on(Some(&registry));
    let observer = owner.controller().clone();
    observer.dispose();
}
