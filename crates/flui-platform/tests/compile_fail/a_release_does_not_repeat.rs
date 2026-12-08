//! An auto-repeated key release cannot be built.

fn main() {
    use flui_platform::input::keyboard::{KeyPress, KeyState};

    let _ = KeyState::Up(KeyPress::AutoRepeat);
}
