//! The pages, by catalog and family.
//!
//! Each catalog's module holds its `shows!` macro and its [`Section`]: the
//! one place that says which catalog root the names of its pages belong to.

use crate::page::Section;

mod cupertino;
mod material;
pub mod motion;
pub(crate) mod stage;
pub(crate) mod swatch;
mod widgets;

/// Every catalog's section, in the order the home lists them.
pub const SECTIONS: &[Section] = &[widgets::SECTION, material::SECTION, cupertino::SECTION];
