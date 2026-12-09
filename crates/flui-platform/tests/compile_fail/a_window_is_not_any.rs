//! A platform window is never downcast to a concrete type (ADR-0151 §8).

fn main() {
    fn downcast(window: &dyn flui_platform::PlatformWindow) {
        let _: &dyn std::any::Any = window;
    }
}
