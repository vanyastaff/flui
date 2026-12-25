//! The record of the seam this crate computes (ADR-0406 §1): [`build`].

use crate::__runtime::WidgetsBinding;

/// The `Build` record: the view each element of `binding` was built from, by its type with any
/// type arguments, a line an element in tree order, indented by its depth. The rows a list built
/// are among them.
///
/// It holds no `ElementId`, key or dirty flag, and nothing of a view's configuration: what a
/// view asks of its render object is the `Configuration` record, so a view that builds the
/// right children with a wrong value leaves this record as it was.
///
/// # Panics
///
/// When the tree is in use further up this thread's stack.
#[must_use]
#[track_caller]
pub fn build(binding: &WidgetsBinding) -> String {
    binding.build_record()
}
