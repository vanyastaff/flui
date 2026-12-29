//! Painting: widgets that fill, decorate, fade, filter or raise the box of a child.

use crate::page::{Family, Page};

mod animated_backdrop_blur;
mod animated_blur;
mod animated_clip;
mod animated_decorated_box;
mod animated_mesh_gradient;
mod annotated_region;
mod backdrop_filter;
mod blend_group;
mod color_filtered;
mod colored_box;
mod custom_paint;
mod decorated_box;
mod drifting_mesh_gradient;
mod ignore_pointer;
mod image_filtered;
mod mask;
mod mesh_gradient_box;
mod opacity;
mod physical_model;
mod physical_shape;
mod repaint_boundary;
mod repeating_decorated_box;
mod scene3d_view;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Paint",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &animated_backdrop_blur::PAGE,
    &animated_blur::PAGE,
    &animated_clip::PAGE,
    &animated_decorated_box::PAGE,
    &animated_mesh_gradient::PAGE,
    &annotated_region::PAGE,
    &backdrop_filter::PAGE,
    &blend_group::PAGE,
    &colored_box::PAGE,
    &color_filtered::PAGE,
    &custom_paint::PAGE,
    &decorated_box::PAGE,
    &drifting_mesh_gradient::PAGE,
    &ignore_pointer::PAGE,
    &image_filtered::PAGE,
    &mask::PAGE,
    &mesh_gradient_box::PAGE,
    &opacity::PAGE,
    &physical_model::PAGE,
    &physical_shape::PAGE,
    &repaint_boundary::PAGE,
    &repeating_decorated_box::PAGE,
    &scene3d_view::PAGE,
];
