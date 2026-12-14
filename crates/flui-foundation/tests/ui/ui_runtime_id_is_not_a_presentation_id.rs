//! A presentation id is a nominal type, not a UI runtime id.

fn main() {
    use flui_foundation::{PresentationId, UiRuntimeId};

    let ui_runtime = UiRuntimeId::new(1);
    let id: PresentationId = ui_runtime;
}
