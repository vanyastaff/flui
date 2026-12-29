//! The fuzz target of the development agent's wire (ADR-0288): the nightly fuzz workflow
//! builds it under `--cfg fuzzing` and libFuzzer mutates what a client writes to a session
//! toward code no input has reached yet, starting from `fuzz/seeds/agent_wire/`. Each input is
//! one conversation with a service whose window shows a counter. A panic, an abort, a line
//! that is not a line of the protocol or an answer nobody asked for ends the run and leaves
//! the input that did it; its replay (docs/testing.md, "Fuzzing") runs that input again
//! in the same build.
//!
//! Built without that flag it holds the conversation of each file named on its command line,
//! with no sanitizer and no allocation limit.

#![cfg_attr(fuzzing, no_main)]

#[path = "../tests/support/agent_wire.rs"]
mod agent_wire;

/// The byte that ends a chunk: no JSON text holds it, so a seed stays readable and the
/// fuzzer still decides where the transport cuts a line.
const CHUNK_END: u8 = 0xFF;
/// Holds the conversation `input` writes: its first byte says whether the client greets
/// first (an odd byte, so `1` in a seed) and the rest is the chunks its transport delivers.
fn converse(input: &[u8]) {
    let Some((greet, written)) = input.split_first() else {
        return;
    };
    agent_wire::client_bytes_are_answered_or_refused_in_whole_lines(greet % 2 == 1, |window| {
        let written = match window {
            Some(window) => agent_wire::naming(written, window.as_bytes()),
            None => written.to_vec(),
        };
        written
            .split(|byte| *byte == CHUNK_END)
            .map(<[u8]>::to_vec)
            .collect()
    });
}

#[cfg(fuzzing)]
libfuzzer_sys::fuzz_target!(|input: &[u8]| converse(input));

#[cfg(not(fuzzing))]
fn main() -> std::io::Result<()> {
    for path in std::env::args_os().skip(1) {
        converse(&std::fs::read(path)?);
    }
    Ok(())
}
