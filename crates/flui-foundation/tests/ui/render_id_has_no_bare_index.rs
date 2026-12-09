//! A generational id has no generation-erasing get().

fn main() {
    use flui_foundation::{Identifier, RenderId};
    let id = RenderId::new(1);
    let _ = id.get();
}
