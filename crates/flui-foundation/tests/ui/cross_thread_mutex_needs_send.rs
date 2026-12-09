//! A cross-thread lock holds only a value that may cross a thread.

fn main() {
    let _ = flui_foundation::sync::CrossThreadMutex::new(std::rc::Rc::new(0));
}
