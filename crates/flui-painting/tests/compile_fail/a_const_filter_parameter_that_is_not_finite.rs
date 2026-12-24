//! Compile-fail test: a filter parameter written as a `const` is checked when
//! it is compiled (ADR-0447 §8). Each of the constants below names the
//! `try_new` a computed number goes through; the finite one compiles.

use flui_painting::paint::{ColorMatrix, FilterAmount, FilterLength, UnitAmount};

const FINITE: FilterLength = FilterLength::new(4.0);

const NAN_LENGTH: FilterLength = FilterLength::new(f64::NAN);
const INFINITE_LENGTH: FilterLength = FilterLength::new(f64::INFINITY);
const NAN_AMOUNT: FilterAmount = FilterAmount::new(f32::NAN);
const INFINITE_AMOUNT: UnitAmount = UnitAmount::new(f32::NEG_INFINITY);
const NAN_CELL: ColorMatrix = ColorMatrix::new({
    let mut cells = [0.0; 20];
    cells[7] = f32::NAN;
    cells
});

fn main() {
    let _ = (FINITE, NAN_LENGTH, INFINITE_LENGTH, NAN_AMOUNT, INFINITE_AMOUNT, NAN_CELL);
}
