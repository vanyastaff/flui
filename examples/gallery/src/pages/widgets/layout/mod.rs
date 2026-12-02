//! Single-child layout widgets.

use crate::page::Page;

mod align;
mod center;
mod padding;
mod sized_box;

pub(super) const PAGES: &[&Page] = &[
    &align::PAGE,
    &center::PAGE,
    &padding::PAGE,
    &sized_box::PAGE,
];
