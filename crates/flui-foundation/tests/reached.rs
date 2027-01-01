//! `ReachedMark`: a value is read only where its making was marked (ADR-0594).

use flui_foundation::reached::ReachedMark;

/// Red-check: `expect_marked` lets every reader through.
///
/// ```diff
/// src/reached.rs
/// -        if !self.0.load(Ordering::Relaxed) {
/// +        if false && !self.0.load(Ordering::Relaxed) {
/// ```
#[test]
fn a_value_read_before_its_making_is_marked_is_refused_aloud() {
    static MADE: ReachedMark = ReachedMark::new();

    let read = flui_foundation::panic::catch(|| MADE.expect_marked());
    assert!(read.is_err(), "nothing was marked, so nothing may be read");

    MADE.mark();
    MADE.expect_marked();
    MADE.mark();
    MADE.expect_marked();
}
