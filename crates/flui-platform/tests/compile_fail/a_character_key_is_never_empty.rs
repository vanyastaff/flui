//! Key::Character is made only by Key::character, never with an empty payload.

fn main() {
    use flui_platform::input::keyboard::Key;

    let _ = Key::Character(String::new());
}
