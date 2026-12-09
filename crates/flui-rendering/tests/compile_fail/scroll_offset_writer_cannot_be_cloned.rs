//! A scroll offset writer is the one writer: it cannot be cloned.

fn main() {
    fn clone_it(writer: flui_rendering::view::ScrollOffsetWriter) {
        let _second: flui_rendering::view::ScrollOffsetWriter = Clone::clone(&writer);
    }
}
