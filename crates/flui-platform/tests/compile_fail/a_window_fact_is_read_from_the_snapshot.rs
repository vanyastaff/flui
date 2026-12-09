//! A window fact is read from the snapshot, never asked of the window.

fn main() {
    fn focused(window: &dyn flui_platform::PlatformWindow) -> bool {
        window.is_focused()
    }
}
