//! Scroll views and what listens to them.

use crate::page::{Family, Page};

mod decorated_sliver;
mod list_wheel_scroll_view;
mod scroll_listener;
mod sliver_clip;
mod sliver_floating_header;
mod sliver_table;
mod sliver_varied_extent_list;
mod tree_sliver;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Scroll",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &scroll_listener::PAGE,
    &list_wheel_scroll_view::PAGE,
    &sliver_varied_extent_list::PAGE,
    &sliver_table::PAGE,
    &tree_sliver::PAGE,
    &sliver_clip::PAGE,
    &sliver_floating_header::PAGE,
    &decorated_sliver::PAGE,
];
