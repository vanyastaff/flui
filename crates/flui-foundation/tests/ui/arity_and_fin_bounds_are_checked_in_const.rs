//! Compile-fail test: out-of-bounds `Fin::<N>::at::<I>()`, inverted
//! `Range<MIN, MAX>`, and `Exact<0>` are rejected at compile time.

use flui_foundation::{Exact, Fin, Range};

const VALID_FIN: Fin<2> = Fin::<2>::at::<1>();
const VALID_RANGE: Range<1, 3> = Range::<1, 3>::new();
const VALID_EXACT: Exact<1> = Exact::<1>::new();

const OUT_OF_BOUNDS_FIN: Fin<2> = Fin::<2>::at::<2>();
const INVERTED_RANGE: Range<5, 2> = Range::<5, 2>::new();
const ZERO_EXACT: Exact<0> = Exact::<0>::new();

fn main() {
    let _ = (
        VALID_FIN,
        VALID_RANGE,
        VALID_EXACT,
        OUT_OF_BOUNDS_FIN,
        INVERTED_RANGE,
        ZERO_EXACT,
    );
}
