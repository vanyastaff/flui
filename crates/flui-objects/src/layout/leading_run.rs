//! The longest leading run of children that fits an extent, with room kept for an indicator
//! after it when not every child fits. `RenderToolbarItems` takes its collapsed row by this rule,
//! and a `RenderWrap` with a maximum number of runs splits its last run by it.

use flui_foundation::geometry::PRECISION_ERROR_TOLERANCE;

/// How many leading children of `extents` (main-axis extents, in order) fit in `available`,
/// `spacing` between neighbours: every child when all of them fit together; otherwise as many as
/// fit with `reserve` held back after them, and `spacing` before the reserve once the run holds a
/// child. The second answer may be zero.
///
/// Each comparison allows [`PRECISION_ERROR_TOLERANCE`], and a run grows as
/// `run + extent + spacing`, the expression and the order `RenderWrap` builds its runs by: a run
/// the wrap broke before a child is one this rule does not extend past it while `spacing` and
/// `reserve` are not negative.
pub(crate) fn leading_run(extents: &[f64], spacing: f64, available: f64, reserve: f64) -> usize {
    if fits_whole(extents, spacing, available) {
        return extents.len();
    }
    let mut run = 0.0;
    let mut len = 0;
    for &extent in extents {
        let grown = if len == 0 {
            extent
        } else {
            run + extent + spacing
        };
        if grown + spacing + reserve - available > PRECISION_ERROR_TOLERANCE {
            break;
        }
        run = grown;
        len += 1;
    }
    len
}

/// Whether every child of `extents` fits in `available` in one run, `spacing` between
/// neighbours: the comparison `RenderWrap` breaks a run by.
fn fits_whole(extents: &[f64], spacing: f64, available: f64) -> bool {
    let mut run = 0.0;
    for (index, &extent) in extents.iter().enumerate() {
        if index == 0 {
            run = extent;
            continue;
        }
        let grown = run + extent + spacing;
        if grown - available > PRECISION_ERROR_TOLERANCE {
            return false;
        }
        run = grown;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::leading_run;

    #[test]
    fn a_run_holds_what_fits_beside_the_reserve() {
        // (extents, spacing, available, reserve, expected)
        let cases: [(&[f64], f64, f64, f64, usize); 11] = [
            (&[], 0.0, 100.0, 10.0, 0),
            // Everything fits: the reserve is not held.
            (&[30.0, 30.0, 30.0], 0.0, 90.0, 10.0, 3),
            (&[30.0, 30.0, 30.0], 5.0, 100.0, 10.0, 3),
            // Not everything fits: the reserve is held after the run.
            (&[30.0, 30.0, 30.0], 0.0, 89.0, 10.0, 2),
            (&[30.0, 30.0, 30.0], 0.0, 89.0, 40.0, 1),
            (&[80.0, 30.0], 0.0, 60.0, 40.0, 0),
            (&[30.0, 30.0, 30.0], 0.0, 0.0, 10.0, 0),
            // The spacing stands between children and before the reserve: 30 + 5 + 30 + 5 + 10.
            (&[30.0, 30.0, 30.0], 5.0, 80.0, 10.0, 2),
            (&[30.0, 30.0, 30.0], 5.0, 79.0, 10.0, 1),
            // A run that fits exactly, within the tolerance.
            (&[30.0, 30.0, 30.0], 5.0, 80.0 - 1e-11, 10.0, 2),
            // The spacing alone breaks the run: 30 + 5 + 30 passes 64.
            (&[30.0, 30.0], 5.0, 64.0, 0.0, 1),
        ];
        for (extents, spacing, available, reserve, expected) in cases {
            assert_eq!(
                leading_run(extents, spacing, available, reserve),
                expected,
                "{extents:?} spaced {spacing} in {available} beside {reserve}"
            );
        }
    }
}
