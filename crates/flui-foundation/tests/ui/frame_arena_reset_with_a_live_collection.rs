//! A collection that is still alive cannot meet the arena's reset.

fn main() {
    use flui_foundation::arena::{FrameArena, FrameVec};

    let mut arena = FrameArena::new();
    let mut kept: FrameVec<'_, u8> = Vec::new_in(&arena);
    kept.push(1);
    arena.reset();
    kept.push(2);
}
