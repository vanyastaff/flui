//! The set of lazy keys is closed: a key type outside the crate names no lazy child.
use flui_rendering::lazy::{IndexBand, LazyKey};
use flui_rendering::lazy::LazySlot;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Signed(i64);

impl LazyKey for Signed {
    type Region = IndexBand;

    fn of_slot(_: LazySlot) -> Option<Self> {
        None
    }
}

fn main() {}
