//! A sealed ledger is not `Clone`: a copy would be a second arena on one seal (ADR-0565 §2).

use flui_foundation::generation::SealedGenSlots;
use flui_foundation::markers::Render;

fn main() {
    let ledger = SealedGenSlots::<Render>::lease().expect("a seal is free");
    let _copy = ledger.clone();
}
