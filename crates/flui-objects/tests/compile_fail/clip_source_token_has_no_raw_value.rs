//! A clip source token gives out no raw value.

fn main() {
    use flui_objects::ClipSourceToken;

    let raw = ClipSourceToken::fresh().get();
    let _ = raw;
}
