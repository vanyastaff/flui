//! Strategies of `proptest` for the types of this crate, behind the `strategy` feature.
//!
//! A strategy lives in the kit of the layer that owns the type it draws (ADR-0400 §5), so a unit
//! test below `flui-testing` reaches it.

use flui_foundation::geometry::Size;
use proptest::prelude::*;

use crate::constraints::BoxConstraints;

/// The smallest and the largest length of one axis, neither above `most`: any length down to 0, one
/// length alone, or two apart.
fn range(most: f64) -> impl Strategy<Value = (f64, f64)> + Clone {
    let length = prop_oneof![
        1 => Just(0.0),
        1 => Just(most),
        4 => (0.0..=most).prop_map(f64::round),
        2 => 0.0..=most,
    ];
    (length.clone(), length, 0_u8..3).prop_map(move |(one, other, kind)| match kind {
        0 => (0.0, one),
        1 => (one, one),
        _ => (one.min(other), one.max(other)),
    })
}

/// Finite constraints that allow no size past `most`: loose, tight or between the two on each axis
/// apart, with a zero and a fraction of a pixel among the lengths.
pub fn bounded_constraints(most: Size) -> impl Strategy<Value = BoxConstraints> + Clone {
    (range(most.width), range(most.height)).prop_map(
        |((min_width, max_width), (min_height, max_height))| {
            BoxConstraints::new(min_width, max_width, min_height, max_height)
        },
    )
}
