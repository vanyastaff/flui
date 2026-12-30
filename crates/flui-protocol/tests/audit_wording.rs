//! The wording of a finding that is the same wherever its element stands.

use flui_protocol::audit::without_measures;

/// A kind of defect is told as `audit.screen` words it, whatever the control's place, size and
/// colour; what a finding quotes tells two controls apart.
#[test]
fn a_kind_of_defect_is_told_without_its_measures() {
    let target = "under the platform's 24 px minimum target";
    let content = "its content does not fit: a Row of 90 × 20 px made at src/shop.rs:14 holds 3 \
                   child(ren) standing up to";
    for (one, other) in [
        (
            format!("this button's hit region is 62.92 × 16.8 logical px, {target}"),
            format!(
                "this button's hit region is 40 × 8 logical px, clipped from its 40 × 16.8 \
                 bounds, {target}"
            ),
        ),
        (
            "the text \"Total\" shows #888888 on #ffffff, a contrast of 3.54:1".to_owned(),
            "the text \"Total\" shows #7a7a7a on #fff0ff, a contrast of 4.2:1".to_owned(),
        ),
        (
            format!("{content} 4 px past its right edge, child 1 (from 0) the first of them"),
            format!(
                "{content} 9.5 px past its right edge and 2 px past its bottom edge, child 0 \
                 (from 0) the first of them"
            ),
        ),
        (
            "at (-5, 3), under 24.".to_owned(),
            "at (5, 3.5), under 9.".to_owned(),
        ),
    ] {
        assert_eq!(without_measures(&one), without_measures(&other), "{one}");
    }
    for (one, other) in [
        ("the text \"Total\" shows", "the text \"Name\" shows"),
        ("this button has no name", "this link has no name"),
        ("made at src/shop.rs:14", "made at src/cart.rs:14"),
    ] {
        assert_ne!(without_measures(one), without_measures(other), "{one}");
    }
}
