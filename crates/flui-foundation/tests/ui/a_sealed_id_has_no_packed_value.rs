//! No function answers an integer that holds a seal (ADR-0565 §1): a render id has no packed
//! value, no generation and no raw constructor, and a seal or a sealed count gives no number.

use flui_foundation::RenderId;
use flui_foundation::generation::Generation;

fn main() {
    let id = RenderId::new(1);
    let _ = id.as_u64();
    let _ = RenderId::from_u64(1 << 32);
    let _ = id.generation();
    let _ = RenderId::new_gen(0, Generation::FIRST);
    let seal = id.seal().expect("a fixture has no seal, but the type is what is asked");
    let _ = u64::from(seal);
    let _ = u64::from(id.sealed_count());
    let _ = id.sealed_count() as u64;
}
