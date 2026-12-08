//! A frame-callback id is minted, never built from a number.

fn main() {
    // A frame-callback id is minted, never built from a number.
    let forged = flui_foundation::FrameCallbackId::new(1);
}
