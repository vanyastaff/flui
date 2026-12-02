//! Clips: widgets that paint only the part of a child inside a shape.

use crate::page::{Family, Page};

mod clip_oval;
mod clip_path;
mod clip_rect;
mod clip_rrect;
mod clip_rsuperellipse;

pub(in crate::pages::widgets) use clip_path::triangle;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Clip",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &clip_oval::PAGE,
    &clip_path::PAGE,
    &clip_rect::PAGE,
    &clip_rrect::PAGE,
    &clip_rsuperellipse::PAGE,
];
