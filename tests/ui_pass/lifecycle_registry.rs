use flui::animation::AnimationRegistry;
use flui::view::LifecycleContext;
use flui::view::environment::AnimationRegistryScope;

fn read(ctx: &dyn LifecycleContext) -> Option<AnimationRegistry> {
    AnimationRegistryScope::maybe_of(ctx)
}

fn main() {
    let _ = read;
}
