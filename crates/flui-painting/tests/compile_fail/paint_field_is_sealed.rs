//! A value read at paint is a field of its source's record: an application
//! cannot name a reader of its own, whose code would run in paint
//! (ADR-0423 §3).

use flui_painting::{RecordField, PaintField};

struct Twice;

impl PaintField<(f64,)> for Twice {
    type Value = f64;

    fn read(record: &(f64,)) -> f64 {
        record.0 * 2.0
    }
}

fn main() {
    let _ = RecordField::<0>;
}
