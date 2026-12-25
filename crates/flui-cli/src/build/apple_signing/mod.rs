//! Signing an Apple bundle, decided before the build compiles.
//!
//! `flui.toml` names the certificate, the team and the provisioning profiles:
//!
//! ```toml
//! [signing.apple]
//! identity = "Apple Development: Jane Doe (XYZ9876543)"  # or its SHA-1 hash, or "-" for ad hoc
//! team = "ABCDE12345"
//! ios_profile = "signing/Notes_Development.mobileprovision"     # relative to flui.toml
//! macos_profile = "signing/Notes_Development.provisionprofile"
//! ```
//!
//! The keychain holds the certificate's key, so no password is named.
//!
//! - An iOS device build with an identity is signed with it, its entitlements
//!   derived from the profile and from what the application declares
//!   ([`entitlements`]); it needs `ios_profile`, since a device installs an
//!   application only with its profile, and a certificate, since a device runs
//!   no ad hoc signature.
//! - A Simulator build is always signed ad hoc, with no device entitlements.
//! - A macOS build with a certificate takes the hardened runtime on each
//!   main executable and a secure timestamp on every code item; it needs
//!   `macos_profile` only when it claims an entitlement a profile must allow,
//!   the associated domains among them. Without a profile it claims no
//!   entitlement.
//! - A build without an identity is not signed, and says so.
//!
//! [`Plan::resolve`] makes every refusal the project or the host decides
//! before cargo runs: the keys, the team a team certificate's common name
//! names, the profile file, read once and bounded in size, and on macOS
//! those bytes decoded by `security cms -D` and checked against the
//! certificate that signs (a common name found in the keychain as
//! `codesign` finds it) and what the bundle claims ([`profile`]). [`Plan::sign`] runs after the bundle is
//! staged in its scratch directory and before it is published: the same
//! bytes written into the bundle, then `codesign` on each nested item and on
//! the bundle, then `codesign --verify` ([`codesign`]). With `--notarize` a
//! macOS bundle then goes to Apple's notary service before it is published ([`notary`]).

mod codesign;
mod entitlements;
mod identity;
#[cfg_attr(
    not(any(target_os = "macos", test)),
    expect(dead_code, reason = "only a Mac stages the bundle that is notarised")
)]
mod notary;
mod plan;
mod profile;
#[cfg(test)]
mod testing;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub(crate) use identity::{Identity, TeamId};
#[cfg(any(target_os = "macos", test))]
pub(crate) use notary::DEADLINE as NOTARY_DEADLINE;
#[cfg(test)]
pub(crate) use notary::sample as sample_notary;
pub(crate) use notary::{Error as NotaryError, Notary};
pub(crate) use plan::{
    BundlePlan, BundlePlatform, Mode, Plan, ProfilePrefix, profile_app_id_prefix,
};

/// `[signing.apple]` in `flui.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// The certificate `codesign` signs with, or `-` for ad hoc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) identity: Option<Identity>,
    /// The team the certificate and the profiles belong to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) team: Option<TeamId>,
    /// The iOS provisioning profile (`.mobileprovision`), relative to the
    /// directory of `flui.toml` unless absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) ios_profile: Option<PathBuf>,
    /// The macOS provisioning profile (`.provisionprofile`), relative to the
    /// directory of `flui.toml` unless absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) macos_profile: Option<PathBuf>,
}

/// How an Apple bundle is signed, as the build reports it in its text and in
/// its `--json` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Signature {
    /// With the certificate `[signing.apple] identity` names.
    Signed,
    /// With that certificate, and notarised by Apple: Gatekeeper opens a copy
    /// that came over the network.
    Notarised,
    /// Ad hoc: no certificate, so it runs only on the Simulator or the Mac
    /// that built it.
    AdHoc,
    /// Not signed.
    Unsigned,
}

impl std::fmt::Display for Signature {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Signed => "signed with the application's certificate",
            Self::Notarised => "signed with the application's certificate and notarised",
            Self::AdHoc => "signed ad hoc",
            Self::Unsigned => "unsigned",
        })
    }
}

/// Why an Apple bundle cannot be signed as `flui.toml` asks.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Error {
    /// A profile is named without a certificate to sign with it.
    #[error(
        "flui.toml: [signing.apple] names `{key}` but no `identity`: name the certificate that \
         signs with the profile"
    )]
    ProfileWithoutIdentity { key: &'static str },
    /// A profile is named without the team to check it against.
    #[error(
        "flui.toml: [signing.apple] names `{key}` but no `team`: name the Team ID the profile is \
         checked against"
    )]
    ProfileWithoutTeam { key: &'static str },
    /// An iOS device build asks for an ad hoc signature.
    #[error(
        "flui.toml: [signing.apple] identity is `-`, but an iOS device runs no ad hoc signed \
         application: name a certificate"
    )]
    AdHocDevice,
    /// An iOS device build names a certificate but no profile.
    #[error(
        "flui.toml: [signing.apple] names an identity but no `ios_profile`: an iOS device \
         installs an application only with the provisioning profile that lists it"
    )]
    DeviceNeedsProfile,
    /// An ad hoc signature is asked for with a profile.
    #[error(
        "flui.toml: [signing.apple] identity is `-`, an ad hoc signature, which takes no \
         profile: remove `{key}` or name a certificate"
    )]
    AdHocWithProfile { key: &'static str },
    /// A Mac bundle with associated domains names no profile to allow them.
    #[error(
        "the application declares the associated domains {domains}, an entitlement only a \
         provisioning profile allows: name `macos_profile` in flui.toml's [signing.apple]"
    )]
    DomainsNeedProfile { domains: String },
    /// Nothing is at the path of the profile `flui.toml` names.
    #[error("flui.toml: [signing.apple] {key} names {}, which does not exist", .path.display())]
    ProfileMissing { key: &'static str, path: PathBuf },
    /// What is at the path of the profile `flui.toml` names is not a
    /// regular file: a directory, a FIFO, a device.
    #[error("flui.toml: [signing.apple] {key} {} is not a file", .path.display())]
    ProfileNotAFile { key: &'static str, path: PathBuf },
    /// The profile file cannot be read.
    #[error("the provisioning profile {} cannot be read: {reason}", .path.display())]
    ProfileUnreadable { path: PathBuf, reason: String },
    /// The profile is larger than any profile is.
    #[error(
        "the provisioning profile {} holds more than the {limit} bytes a profile needs",
        .path.display()
    )]
    ProfileTooLarge { path: PathBuf, limit: u64 },
    /// The common name of a certificate issued to a team names another team
    /// than `team`.
    #[error(
        "flui.toml: [signing.apple] identity is a certificate of team {named}, by the Team ID its \
         common name ends with, not of [signing.apple] team {team}"
    )]
    IdentityOfOtherTeam { named: String, team: TeamId },
    /// `security find-identity` could not list the keychain's identities.
    #[error(
        "`security find-identity -v -p codesigning` could not list the keychain's signing \
         identities: {reason}"
    )]
    KeychainUnlisted { reason: String },
    /// No valid signing identity's common name contains `identity`.
    #[error(
        "flui.toml: [signing.apple] identity `{name}` names no valid code-signing identity in the \
         keychain; `security find-identity -v -p codesigning` lists those `codesign` signs with"
    )]
    IdentityNotInKeychain { name: String },
    /// Several certificates match `identity`, which `codesign` refuses.
    #[error(
        "flui.toml: [signing.apple] identity `{name}` matches several certificates in the \
         keychain, which `codesign` refuses: {matches}; name one by its whole common name or its \
         SHA-1 hash"
    )]
    IdentityAmbiguous { name: String, matches: String },
    /// Signing was asked for on a host without `codesign` and `security`.
    #[error(
        "flui.toml's [signing.apple] signs with `codesign` and `security`, which only macOS has: \
         build on a Mac, or list what would run with `--dry-run`"
    )]
    NeedsMacos,
    /// `security cms -D` could not decode the profile.
    #[error("`security cms -D` could not decode the provisioning profile {}: {reason}", .path.display())]
    Undecodable { path: PathBuf, reason: String },
    /// The profile does not allow the bundle.
    #[error("the provisioning profile {} {refusal}", .path.display())]
    Profile {
        path: PathBuf,
        refusal: profile::Refusal,
    },
}
