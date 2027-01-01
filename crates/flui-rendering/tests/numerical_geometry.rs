//! Public numerical geometry at finite extremes.
use flui_rendering::constraints::BoxConstraints;

fn diagonal(width: f64, height: f64, expected: f64) {
    let measured = BoxConstraints::new(0.0, width, 0.0, height).max_diagonal();
    assert!(
        (measured / expected - 1.0).abs() < 2e-15,
        "diagonal {measured}, expected {expected}"
    );
}
// Scaled 3-4-5 triangles are an independent exact geometry oracle.
#[test]
fn three_four_five_diagonal() {
    diagonal(3.0, 4.0, 5.0);
}
#[test]
fn diagonal_near_1e200_stays_finite() {
    diagonal(3e200, 4e200, 5e200);
}
#[test]
fn diagonal_near_1e_minus_200_stays_above_zero() {
    diagonal(3e-200, 4e-200, 5e-200);
}
#[test]
fn unbounded_constraints_have_an_infinite_diagonal() {
    assert_eq!(BoxConstraints::UNCONSTRAINED.max_diagonal(), f64::INFINITY);
}
#[test]
fn empty_constraints_have_a_zero_diagonal() {
    assert_eq!(BoxConstraints::new(0.0, 0.0, 0.0, 0.0).max_diagonal(), 0.0);
}
