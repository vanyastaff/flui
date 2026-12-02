//! Single-child layout widgets.

use crate::page::{Family, Page};

mod align;
mod aspect_ratio;
mod center;
mod constrained_box;
mod container;
mod first_that_fits;
mod fitted_box;
mod fractional_translation;
mod fractionally_sized_box;
mod intrinsic_height;
mod intrinsic_width;
mod limited_box;
mod padding;
mod rotated_box;
mod sized_box;
mod transform;
mod unconstrained_box;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Layout",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &align::PAGE,
    &aspect_ratio::PAGE,
    &center::PAGE,
    &constrained_box::PAGE,
    &container::PAGE,
    &first_that_fits::PAGE,
    &fitted_box::PAGE,
    &fractional_translation::PAGE,
    &fractionally_sized_box::PAGE,
    &intrinsic_height::PAGE,
    &intrinsic_width::PAGE,
    &limited_box::PAGE,
    &padding::PAGE,
    &rotated_box::PAGE,
    &sized_box::PAGE,
    &transform::PAGE,
    &unconstrained_box::PAGE,
];
