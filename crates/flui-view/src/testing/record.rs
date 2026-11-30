//! The record of the seam this crate computes (ADR-0406 §1): [`build`].

use flui_foundation::testing::record::{Kept, Record};

use crate::tree::ElementTree;

/// The `Build` record: the view each element was built from, by its type with any type
/// arguments, a line an element in tree order, indented by its depth.
///
/// It holds no `ElementId`, key or dirty flag, and nothing of a view's configuration: what a
/// view asks of its render object is the `Configuration` record, so a view that builds the
/// right children with a wrong value leaves this record as it was.
#[must_use]
pub fn build(tree: &ElementTree) -> String {
    let mut record = Record::new();
    record.tree(0, tree, Kept::kind());
    record.finish()
}
