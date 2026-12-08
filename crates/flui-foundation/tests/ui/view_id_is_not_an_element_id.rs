//! An identifier of one domain is not an identifier of another.

fn main() {
    use flui_foundation::{ViewId, ElementId};

    let view_id = ViewId::new(1);
    let id: ElementId = view_id;
}
