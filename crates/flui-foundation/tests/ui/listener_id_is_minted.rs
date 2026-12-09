//! A listener id is minted, never built from a number.

fn main() {
    // A listener id is minted, never built from a number.
    let forged = flui_foundation::ListenerId::new(1);
}
