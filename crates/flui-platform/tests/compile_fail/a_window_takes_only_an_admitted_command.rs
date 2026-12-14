//! A window applies only a command WindowCommand::admit built.

fn main() {
    fn show(window: &dyn flui_platform::PlatformWindow) {
        let _ = window.apply(flui_platform::WindowCommand::Show);
    }
}
