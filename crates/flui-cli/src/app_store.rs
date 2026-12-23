//! App Store Connect: what `flui.toml` names to reach it, and the upload of an
//! iOS archive.
//!
//! ```toml
//! [app_store]
//! key = "signing/AuthKey_2X9R4HXF34.p8"            # relative to flui.toml; keep it out of git
//! key_id = "2X9R4HXF34"
//! issuer = "57246542-96fe-1a63-e053-0824d011072a"  # absent for an individual key
//! ```
//!
//! The API key is the one Apple issues under Users and Access, Integrations.
//! It stands in for an Apple Account: no password is asked for, and no
//! two-factor code, so an upload runs in CI.
//!
//! The archive goes through the App Store Connect API's build uploads
//! ([`connect`]), which any host can speak; Apple's own uploaders run on a Mac
//! or in a Java runtime.

pub(crate) mod archive;
pub(crate) mod connect;
pub(crate) mod key;
#[cfg(test)]
pub(crate) mod testing;

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use key::{IssuerId, KeyId};

/// `[app_store]` in `flui.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Settings {
    /// The key file Apple gives once (`AuthKey_<key id>.p8`), relative to the
    /// directory of `flui.toml` unless absolute.
    pub(crate) key: PathBuf,
    /// The key's identifier.
    pub(crate) key_id: KeyId,
    /// The team the key belongs to; an individual key names none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) issuer: Option<IssuerId>,
}

/// Why an archive did not reach App Store Connect.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Error {
    /// The key file cannot sign for the account.
    #[error("flui.toml: [app_store] key {}: {reason}", .path.display())]
    Key { path: PathBuf, reason: String },
    /// The archive is not one App Store Connect takes.
    #[error("{}: {reason}", .path.display())]
    Archive { path: PathBuf, reason: String },
    /// No application of the account has the archive's bundle identifier.
    #[error(
        "the account has no application {bundle_id}: add it at \
         https://appstoreconnect.apple.com/apps, or give the key access to it"
    )]
    NoApplication { bundle_id: String },
    /// App Store Connect answered no.
    #[error("App Store Connect refused {what}: {reason}")]
    Refused { what: &'static str, reason: String },
    /// App Store Connect gave no answer, or one that says nothing.
    #[error("App Store Connect did not answer {what}: {reason}")]
    NoAnswer { what: &'static str, reason: String },
}
