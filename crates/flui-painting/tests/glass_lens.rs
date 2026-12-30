//! What a lens of glass states of its pane.

use flui_foundation::geometry::{Corners, Radius};
use flui_painting::paint::{FilterLength, GlassLens};

/// A lens that states no rim takes one by the pane: a fifth of its shorter side, to 20 at the most.
#[test]
fn a_rim_follows_the_pane() {
    let own = GlassLens::new(4.0).parts();
    assert_eq!(own.rim_over(40.0), (8.0, 1.8 * 8.0));
    assert_eq!(own.rim_over(400.0), (20.0, 36.0));
    let bevel = GlassLens::new(4.0).bevel(FilterLength::new(10.0));
    assert_eq!(bevel.parts().rim_over(40.0), (10.0, 18.0));
    let both = bevel.depth(FilterLength::new(3.0));
    assert_eq!(both.parts().rim_over(40.0), (10.0, 3.0));
    assert_eq!(own.corners, Corners::all(Radius::circular(4.0)));
}
