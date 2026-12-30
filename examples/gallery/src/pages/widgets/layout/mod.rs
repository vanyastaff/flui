//! Layout widgets: those that size and place one child, and the tables, flows and delegates.

use crate::page::{Family, Page};

mod align;
mod aspect_ratio;
mod baseline;
mod center;
mod constrained_box;
mod container;
mod custom_multi_child_layout;
mod custom_single_child_layout;
mod first_that_fits;
mod fitted_box;
mod flow;
mod fractional_translation;
mod fractionally_sized_box;
mod geometry_observer;
mod grid;
mod ignore_baseline;
mod intrinsic_height;
mod intrinsic_width;
mod layout_builder;
mod limited_box;
mod list_body;
mod overflow_bar;
mod overflow_box;
mod padding;
mod preferred_size;
mod rotated_box;
mod sized_box;
mod sized_overflow_box;
mod space_3d;
mod table;
mod transform;
mod transform_3d;
mod unconstrained_box;
mod visibility_observer;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Layout",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &align::PAGE,
    &aspect_ratio::PAGE,
    &baseline::PAGE,
    &center::PAGE,
    &constrained_box::PAGE,
    &container::PAGE,
    &custom_multi_child_layout::PAGE,
    &custom_single_child_layout::PAGE,
    &first_that_fits::PAGE,
    &fitted_box::PAGE,
    &flow::PAGE,
    &fractional_translation::PAGE,
    &fractionally_sized_box::PAGE,
    &geometry_observer::PAGE,
    &grid::PAGE,
    &ignore_baseline::PAGE,
    &intrinsic_height::PAGE,
    &intrinsic_width::PAGE,
    &layout_builder::PAGE,
    &limited_box::PAGE,
    &list_body::PAGE,
    &overflow_bar::PAGE,
    &overflow_box::PAGE,
    &padding::PAGE,
    &preferred_size::PAGE,
    &rotated_box::PAGE,
    &sized_box::PAGE,
    &sized_overflow_box::PAGE,
    &space_3d::PAGE,
    &table::PAGE,
    &transform::PAGE,
    &transform_3d::PAGE,
    &unconstrained_box::PAGE,
    &visibility_observer::PAGE,
];
