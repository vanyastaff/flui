//! The fuzz target of a text field's controller, `TextEditingController`: the nightly fuzz
//! workflow builds it under `--cfg fuzzing`, and libFuzzer mutates lists of
//! steps toward code no list has reached yet, starting from `seeds/`. A state
//! other than that of the model in `tests/editing_model.rs` ends the run and leaves
//! the input that did it (docs/testing.md, "Fuzzing").
//!
//! Built without that flag it follows each file named on its command line.

#![cfg_attr(fuzzing, no_main)]

#[path = "../tests/drawn.rs"]
mod drawn;
#[path = "../tests/editing_model.rs"]
mod editing_model;

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|bytes: &[u8]| editing_model::follow_bytes(bytes));

#[cfg(not(fuzzing))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        editing_model::follow_bytes(&std::fs::read(path)?);
    }
    Ok(())
}
