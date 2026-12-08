//! Host/plugin ABI-compatibility handshake.
//!
//! `Scene` is `repr(Rust)` and crosses the dlopen boundary by raw pointer, so
//! the ONLY thing that makes the transfer sound is that the host and the
//! plugin are the same compiler's view of the same source. The loaders check
//! it: every plugin macro exports an `flui_*_abi_token` symbol returning
//! [`abi_token`] as computed inside the plugin's compilation, and each loader
//! compares it against the host's own value before accepting the library.
//!
//! The token folds in:
//!
//! - the exact `rustc -vV` identity (captured by this crate's build script) —
//!   `repr(Rust)` layout may legally change between compiler versions;
//! - this crate's version and `SYMBOL_REVISION` — the plugin ABI itself
//!   (symbol set, signatures, calling conventions) changes between releases
//!   too, and an image built before such a change must be refused rather
//!   than called with arguments it does not take;
//! - `size_of`/`align_of` of [`Scene`] — a direct tripwire for layout drift
//!   of the payload type actually transferred (a plugin's hand-built tree is
//!   made a version inside the plugin and never crosses);
//! - the `TypeId` of one type from each framework crate the two images share
//!   (`flui-layer`, `flui-rendering`, `flui-view`). A `TypeId` names the
//!   compiled instance of its crate, so an image built by a separate Cargo
//!   invocation that unified the crates' features differently links other
//!   instances, whose `TypeId`s and `static`s diverge from the host's: an
//!   inherited lookup by `TypeId` misses and a process-wide table is empty
//!   in the plugin. That image is refused at load instead of failing on its
//!   first frame.
//!
//! Equal tokens do not *prove* layout equality (same size/align can hide a
//! field reorder within one compiler version if the sources diverged), but
//! with the toolchain pinned and both artifacts built from one worktree in
//! one Cargo invocation, the only supported dev-loop, a mismatch reliably
//! means "rebuild the other half", and a match restores the premise the
//! transfer was designed around.

use std::any::TypeId;
use std::hash::{DefaultHasher, Hash, Hasher};

use flui_sdk::hooks::{Scene, TextContextHandle};
use flui_sdk::view::BoxedView;

/// The revision of the generated symbol families' signatures. It changes
/// with every change to a `flui_*` symbol a plugin macro emits or a loader
/// calls, such as an argument a build entry gains.
const SYMBOL_REVISION: u32 = 2;

/// One type of each framework crate whose compiled instance the host and a
/// plugin image must share: `flui-layer` (the scene that crosses),
/// `flui-rendering` (the text context) and `flui-view` (the element tree's
/// `TypeId`-keyed lookups).
fn crate_instances() -> [TypeId; 3] {
    [
        TypeId::of::<Scene>(),
        TypeId::of::<TextContextHandle>(),
        TypeId::of::<BoxedView>(),
    ]
}

/// The ABI-compatibility token for THIS compilation of the plugin boundary.
///
/// Host and plugin each compute their own; the loaders refuse a library whose
/// token differs. See the module docs for what it folds in and what a match
/// does (and does not) guarantee.
#[must_use]
pub fn abi_token() -> u64 {
    token(&crate_instances())
}

/// The token over this compilation's identity and the crate `instances`.
fn token(instances: &[TypeId]) -> u64 {
    let mut hasher = DefaultHasher::new();
    env!("FLUI_HOT_RELOAD_RUSTC_VERSION").hash(&mut hasher);
    env!("CARGO_PKG_VERSION").hash(&mut hasher);
    SYMBOL_REVISION.hash(&mut hasher);
    core::mem::size_of::<Scene>().hash(&mut hasher);
    core::mem::align_of::<Scene>().hash(&mut hasher);
    instances.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An image that links another instance of any one framework crate
    /// computes another token: each instance's `TypeId` is in it.
    #[test]
    fn another_instance_of_a_framework_crate_changes_the_token() {
        let shared = crate_instances();
        assert_eq!(abi_token(), token(&shared));
        for crate_index in 0..shared.len() {
            let mut split = shared;
            split[crate_index] = TypeId::of::<u8>();
            assert_ne!(
                token(&split),
                abi_token(),
                "instance {crate_index} is part of the token"
            );
        }
    }
}
