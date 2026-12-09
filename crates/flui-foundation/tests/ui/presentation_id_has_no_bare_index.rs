//! A presentation id has no generation-erasing get().

fn main() {
    use flui_foundation::{Identifier, PresentationId};

    let presentation = PresentationId::new(1);
    let _ = presentation.get();
}
