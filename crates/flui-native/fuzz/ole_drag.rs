//! The fuzz target of the Windows host's reader of what crosses an OLE drag (the pure part of
//! `drag::windows`, built on every target with the `testing` feature): the nightly fuzz
//! workflow builds it under `--cfg fuzzing` and libFuzzer mutates its inputs toward code no
//! input has reached yet, starting from `fuzz/seeds/ole_drag/`. Each input is the bytes
//! another process put in a clipboard format, read in each format the host fetches.
//! A panic or an abort ends the run and leaves the input that did it; its replay
//! (docs/testing.md, "Fuzzing") runs that input again in the same build.
//!
//! Built without that flag it holds the property over each file named on its command line.

#![cfg_attr(fuzzing, no_main)]

use flui_native::testing::foreign_bytes::ole_foreign_bytes_decode_within_their_size_or_fail_typed as property;

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|input: &[u8]| property(input));

#[cfg(not(fuzzing))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        property(&std::fs::read(path)?);
    }
    Ok(())
}
