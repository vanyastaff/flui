//! The fuzz target of a mounted `Router`: the nightly fuzz
//! workflow builds it under `--cfg fuzzing`, and libFuzzer mutates lists of
//! steps toward code no list has reached yet, starting from `seeds/`. A state
//! other than that of the model in `tests/router_model.rs` ends the run and leaves
//! the input that did it (docs/testing.md, "Fuzzing").
//!
//! Built without that flag it follows each file named on its command line.

#![cfg_attr(fuzzing, no_main)]

#[path = "../tests/drawn.rs"]
mod drawn;
#[path = "../tests/router_model.rs"]
mod router_model;

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|bytes: &[u8]| router_model::follow_bytes(bytes));

#[cfg(not(fuzzing))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        router_model::follow_bytes(&std::fs::read(path)?);
    }
    Ok(())
}
