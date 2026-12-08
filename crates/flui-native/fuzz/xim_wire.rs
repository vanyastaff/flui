//! The fuzz target of the X11 input method client's reader of what the X server sends (the
//! XIM codec): the nightly fuzz workflow builds it under `--cfg fuzzing` and libFuzzer
//! mutates its inputs toward code no input has reached yet, starting from
//! `fuzz/seeds/xim_wire/`. Each input is one message as the server sends it, read also as
//! COMPOUND_TEXT.
//! A panic or an abort ends the run and leaves the input that did it; its replay
//! (docs/testing.md, "Fuzzing") runs that input again in the same build.
//!
//! Built without that flag it holds the property over each file named on its command line.
//! Off Linux, where the codec is not built, it refuses to run.

#![cfg_attr(fuzzing, no_main)]

#[cfg(x11_host)]
use flui_native::testing::foreign_bytes::xim_server_bytes_decode_or_are_refused as property;

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|input: &[u8]| property(input));

#[cfg(all(not(fuzzing), x11_host))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        property(&std::fs::read(path)?);
    }
    Ok(())
}

#[cfg(all(not(fuzzing), not(x11_host)))]
fn main() -> Result<(), &'static str> {
    Err("the XIM codec is built on Linux with the `x11` feature only")
}
