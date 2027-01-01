//! Widgets that speak for the application to the system around it.

use crate::page::{Family, Page};

mod fullscreen;
mod hold_orientation;
mod inherited_theme_capture;
mod keep_screen_on;
mod map;
mod native_view;
mod signal_builder;
mod video_view;
mod web_view;

/// The family's heading on the home and its pages, in the order the home lists them.
pub(super) const FAMILY: Family = Family {
    title: "Application",
    pages: PAGES,
};

const PAGES: &[&Page] = &[
    &keep_screen_on::PAGE,
    &fullscreen::PAGE,
    &hold_orientation::PAGE,
    &inherited_theme_capture::PAGE,
    &map::PAGE,
    &native_view::PAGE,
    &signal_builder::PAGE,
    &web_view::PAGE,
    &video_view::PAGE,
];
