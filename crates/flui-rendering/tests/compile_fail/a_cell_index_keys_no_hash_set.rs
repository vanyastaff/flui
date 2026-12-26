//! A `CellIndex` is ordered and not hashed: a table of cells is a sorted buffer.

use std::collections::HashSet;
use std::hash::Hash;

use flui_rendering::lazy::CellIndex;

fn keyed_by_hash<K: Hash + Eq>(_cells: &HashSet<K>) {}

fn main() {
    let cells = HashSet::<CellIndex>::new();
    keyed_by_hash(&cells);
}
