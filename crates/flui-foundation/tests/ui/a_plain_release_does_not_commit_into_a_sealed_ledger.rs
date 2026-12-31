//! A plain ledger's step does not commit into a sealed ledger (ADR-0565 §2).

use flui_foundation::generation::{GenSlots, SealedGenSlots};
use flui_foundation::markers::Render;

fn main() {
    let mut plain = GenSlots::new();
    plain.mint_fresh();
    let step = plain.peek(0).expect("the slot steps");
    let mut sealed = SealedGenSlots::<Render>::lease().expect("a seal is free");
    sealed.commit(step);
}
