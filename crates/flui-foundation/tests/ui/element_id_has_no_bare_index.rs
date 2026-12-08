//! An element id has no generation-erasing get().

fn main() {
    use flui_foundation::{ElementId, Identifier};
    let id = ElementId::new(1);
    let _ = id.get();
}
