//! A cross-thread reentrant lock holds only a value that may cross a thread.

fn main() {
    let _ = flui_foundation::sync::CrossThreadReentrantMutex::new(std::rc::Rc::new(0));
}
