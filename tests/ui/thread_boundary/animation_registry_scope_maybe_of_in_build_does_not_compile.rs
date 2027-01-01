use flui::view::BuildContext;
use flui::view::environment::AnimationRegistryScope;

fn read(ctx: &dyn BuildContext) {
    let _ = AnimationRegistryScope::maybe_of(ctx);
}

fn main() {
    let _ = read;
}
