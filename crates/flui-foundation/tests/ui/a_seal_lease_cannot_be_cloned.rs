//! A seal lease is not `Clone`: two live arenas never share a seal (ADR-0565 §3).

use flui_foundation::generation::SealPool;
use flui_foundation::markers::Render;

static TABLE: SealPool<Render> = SealPool::new();

fn main() {
    let lease = TABLE.lease().expect("a seal is free");
    let _copy = lease.clone();
}
