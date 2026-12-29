//! The two key forms are the only ones: no crate writes a third (ADR-0565 §1).

use flui_foundation::KeyForm;

enum WideKey {}

impl KeyForm for WideKey {
    const SLOT_BITS: u32 = 40;
}

fn main() {}
