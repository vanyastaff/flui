//! Typed bindings of the Android SDK members the providers call (ADR-0377 §5): `jni`'s
//! `bind_java_type!` declarations that `tools/android-sdk-bindings.sh` generates with `jbindgen`
//! from `android.jar`, for the members `members.txt` lists. A misspelt class, method or
//! descriptor is a name these modules do not declare, so it does not compile.
//!
//! A type named `…Api<N>` holds members that need API level N: `jni` looks up every method of a
//! binding when the binding is first used, so such a type is used only behind a gate that the
//! device's API level passes.

#![expect(
    elided_lifetimes_in_paths,
    reason = "the `bind_java_type!` expansion writes impls without the anonymous lifetime"
)]
#![expect(
    clippy::transmute_ptr_to_ptr,
    reason = "the `bind_java_type!` expansion of `is_instance_of` transmutes a reference to its supertype"
)]
#![expect(
    clippy::allow_attributes_without_reason,
    reason = "the `bind_java_type!` input of `Intent`'s overloaded constructor and `putExtra` carries `#[allow(non_snake_case)]`"
)]
#![expect(
    clippy::too_many_arguments,
    reason = "`ContentResolver.query` takes eight arguments counting `self` and the environment, which the binding passes on as written"
)]

pub(crate) mod android;
pub(crate) mod java;
pub(crate) mod javax;
