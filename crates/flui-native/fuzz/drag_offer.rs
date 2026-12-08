//! The fuzz target of the X11 and Wayland drags' reader of what a drag source sends
//! (`drag::offers::Kind`): the nightly fuzz workflow builds it under `--cfg fuzzing` and
//! libFuzzer mutates its inputs toward code no input has reached yet, starting from
//! `fuzz/seeds/drag_offer/`. Each input is the bytes a drag source sends, read as every kind
//! a drag's types offer.
//! A panic or an abort ends the run and leaves the input that did it; its replay
//! (docs/testing.md, "Fuzzing") runs that input again in the same build.
//!
//! Built without that flag it holds the property over each file named on its command line.
//! Off Linux, where the reader is not built, it refuses to run.

#![cfg_attr(fuzzing, no_main)]

#[cfg(any(wayland_host, x11_host))]
use flui_native::testing::foreign_bytes::drag_source_bytes_make_their_measured_length as property;

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|input: &[u8]| property(input));

#[cfg(all(not(fuzzing), any(wayland_host, x11_host)))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        property(&std::fs::read(path)?);
    }
    Ok(())
}

#[cfg(all(not(fuzzing), not(any(wayland_host, x11_host))))]
fn main() -> Result<(), &'static str> {
    Err("the drag offer reader is built on Linux with the `wayland` or `x11` feature only")
}
