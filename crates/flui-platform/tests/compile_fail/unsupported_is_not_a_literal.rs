//! Unsupported is built by Unsupported::new, never written as a literal.

fn main() {
    use flui_platform::{Unsupported, UnsupportedReason};

    let forged = Unsupported {
        reason: UnsupportedReason::NotOnThisPlatform,
    };
}
