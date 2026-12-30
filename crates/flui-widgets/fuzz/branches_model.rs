//! The fuzz target of the tabs of a mounted `Router` shown by `Branches`: the nightly fuzz
//! workflow builds it under `--cfg fuzzing`, and libFuzzer mutates lists of
//! steps toward code no list has reached yet, starting from `seeds/`. A state
//! other than that of the model in `tests/branches_model.rs` ends the run and leaves
//! the input that did it (docs/testing.md, "Fuzzing").
//!
//! Built without that flag it follows each file named on its command line.

#![cfg_attr(fuzzing, no_main)]

#[path = "../tests/branches_model.rs"]
mod branches_model;
#[path = "../tests/drawn.rs"]
mod drawn;

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|bytes: &[u8]| branches_model::follow_bytes(bytes));

#[cfg(not(fuzzing))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        branches_model::follow_bytes(&std::fs::read(path)?);
    }
    Ok(())
}
