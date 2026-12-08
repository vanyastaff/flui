//! The fuzz target of the Wayland host's reader of a compositor's arrays (a toplevel
//! configure's states, `wm_capabilities`): the nightly fuzz workflow builds it under
//! `--cfg fuzzing` and libFuzzer mutates its inputs toward code no input has reached yet,
//! starting from `fuzz/seeds/wayland_arrays/`. Each input is one array as the compositor
//! sends it.
//! A panic or an abort ends the run and leaves the input that did it; its replay
//! (docs/testing.md, "Fuzzing") runs that input again in the same build.
//!
//! Built without that flag it holds the property over each file named on its command line.
//! Off Linux, where the reader is not built, it refuses to run.

#![cfg_attr(fuzzing, no_main)]

#[cfg(wayland_host)]
use flui_native::testing::foreign_bytes::wayland_arrays_read_as_their_whole_values as property;

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|input: &[u8]| property(input));

#[cfg(all(not(fuzzing), wayland_host))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        property(&std::fs::read(path)?);
    }
    Ok(())
}

#[cfg(all(not(fuzzing), not(wayland_host)))]
fn main() -> Result<(), &'static str> {
    Err("the Wayland array reader is built on Linux with the `wayland` feature only")
}
