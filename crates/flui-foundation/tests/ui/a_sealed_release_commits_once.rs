//! A sealed step commits once: `commit` takes it by value (ADR-0565 §2).

use flui_foundation::generation::SealedGenSlots;
use flui_foundation::markers::Render;

fn main() {
    let mut ledger = SealedGenSlots::<Render>::lease().expect("a seal is free");
    ledger.mint_fresh().expect("a fresh slot");
    let step = ledger.peek(0).expect("the slot steps");
    ledger.commit(step);
    ledger.commit(step);
}
