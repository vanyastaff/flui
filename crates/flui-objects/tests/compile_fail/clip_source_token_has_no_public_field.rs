//! A clip source token cannot be destructured or built from its field.

fn main() {
    use flui_objects::ClipSourceToken;

    let ClipSourceToken(..) = ClipSourceToken::fresh();
}
