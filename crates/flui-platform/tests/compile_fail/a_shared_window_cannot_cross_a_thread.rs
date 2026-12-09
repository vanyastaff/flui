//! A shared window cannot be sent to another thread.

fn main() {
    fn send(window: std::rc::Rc<dyn flui_platform::PlatformWindow>) {
        std::thread::spawn(move || window.request_redraw());
    }
}
