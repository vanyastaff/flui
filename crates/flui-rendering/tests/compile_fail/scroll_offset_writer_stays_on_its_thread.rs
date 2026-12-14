//! A scroll offset writer cannot cross a thread.

fn main() {
    fn send<T: Send>(_: T) {}
    let (_position, writer) = flui_rendering::view::ScrollPosition::with_writer(0.0);
    send(writer);
}
