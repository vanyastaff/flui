//! A focus identity cannot name a pointer.

fn main() {
    use flui_interaction::{ids::PointerId, focus::FocusNode};
    fn process_pointer(id: PointerId) {}
    process_pointer(FocusNode::new().id()); // A focus identity cannot name a pointer.
}
