//! flui-assets's root `tests/*.rs` files, compiled as modules of one binary. A test
//! that writes process-global state keeps its own `[[test]]` target instead (see
//! `Cargo.toml`).

#![allow(
    clippy::disallowed_methods,
    reason = "tests of this crate that ask for what production may not are not moved yet (ADR-0634 §3)"
)]

mod cases;
mod image_load;
mod ktx2_sources;
#[allow(
    dead_code,
    reason = "shared with the decode-scheduling binary, which uses the IO handle"
)]
mod lanes;
mod local_sources;
mod network_load;
mod pixel_limit;
mod sized_entries;
mod viewport_priority;
