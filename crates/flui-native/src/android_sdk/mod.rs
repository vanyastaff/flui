//! Typed bindings of the Android SDK members the host calls (ADR-0377 §5): `jni`'s
//! `bind_java_type!` declarations that `tools/android-sdk-bindings.sh` generates with `jbindgen`
//! from `android.jar`, for the members `members.txt` lists. A misspelt class, method or
//! descriptor is a name these modules do not declare, so it does not compile.
//!
//! A type named `…Api<N>` holds members that need API level N: `jni` looks up every method of a
//! binding when the binding is first used, so such a type is used only behind a gate that the
//! device's API level passes.

#![allow(
    missing_docs,
    elided_lifetimes_in_paths,
    clippy::allow_attributes,
    clippy::allow_attributes_without_reason,
    reason = "jbindgen's output and the `bind_java_type!` expansion: undocumented items, bare `allow(non_snake_case)` on overloads, impls without the anonymous lifetime"
)]

pub(crate) mod android;
