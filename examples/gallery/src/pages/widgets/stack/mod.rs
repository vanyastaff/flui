//! Stacks and the children placed in them.

use crate::page::Page;

mod indexed_stack;
mod positioned;
mod stack;

pub(super) const PAGES: &[&Page] = &[&indexed_stack::PAGE, &positioned::PAGE, &stack::PAGE];
