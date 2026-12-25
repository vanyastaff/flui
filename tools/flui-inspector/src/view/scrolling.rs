//! Rows of one height, scrolled to.

use flui::widgets::ScrollController;

/// Scrolls the rows down to `at`, or as far as they go.
pub(super) fn scroll_to(scroll: &ScrollController, at: f64) {
    // Refused only while the rows are being built, and this runs after the frame.
    let _ = scroll.jump_to(at.clamp(0.0, scroll.max_scroll_extent().max(0.0)));
}

/// Scrolls the rows, each `height` high, until `row` is in the middle, unless it is in view.
pub(super) fn reveal(scroll: &ScrollController, row: usize, height: f64) {
    #[expect(clippy::cast_precision_loss, reason = "no list has 2^52 rows")]
    let top = row as f64 * height;
    let (at, room) = (scroll.pixels(), scroll.viewport_dimension_pixels());
    if top < at || top + height > at + room {
        scroll_to(scroll, top - (room - height) / 2.0);
    }
}
