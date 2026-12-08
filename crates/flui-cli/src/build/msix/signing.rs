//! `[signing.windows]`: who publishes a package and the key `signtool` signs
//! it with, a `.pfx` file or a certificate in the user's store.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::Error;
use super::publisher::Publisher;

/// The environment variable holding a `.pfx` certificate's password.
pub(crate) const CERTIFICATE_PASSWORD_ENV: &str = "FLUI_WINDOWS_CERTIFICATE_PASSWORD";

/// The hex digits of a certificate's SHA-1 thumbprint.
const THUMBPRINT_DIGITS: usize = 40;

/// `[signing.windows]` in `flui.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowsSigning {
    /// The package's publisher, the subject of the signing certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) publisher: Option<Publisher>,
    /// The signing certificate (`.pfx`), relative to the directory of
    /// `flui.toml` unless absolute; its password comes from
    /// [`CERTIFICATE_PASSWORD_ENV`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) certificate: Option<PathBuf>,
    /// The SHA-1 thumbprint of a certificate in the user's certificate
    /// store, which signs without a password; never with `certificate`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) thumbprint: Option<Thumbprint>,
    /// The RFC 3161 time-stamp server that countersigns the signature, so it
    /// stays valid after the certificate expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) timestamp_url: Option<TimestampUrl>,
}

/// A certificate's SHA-1 thumbprint: 40 hex digits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Thumbprint(String);

impl Thumbprint {
    /// Check `thumbprint`.
    ///
    /// # Errors
    ///
    /// The rule it breaks, for `flui.toml`'s error.
    pub(crate) fn try_new(thumbprint: impl Into<String>) -> Result<Self, String> {
        let thumbprint = thumbprint.into();
        if thumbprint.len() == THUMBPRINT_DIGITS
            && thumbprint.chars().all(|c| c.is_ascii_hexdigit())
        {
            Ok(Self(thumbprint))
        } else {
            Err(format!(
                "`{}` is not a certificate thumbprint: {THUMBPRINT_DIGITS} hex digits, no spaces",
                thumbprint.escape_debug()
            ))
        }
    }
}

impl TryFrom<String> for Thumbprint {
    type Error = String;

    fn try_from(thumbprint: String) -> Result<Self, String> {
        Self::try_new(thumbprint)
    }
}

impl From<Thumbprint> for String {
    fn from(thumbprint: Thumbprint) -> Self {
        thumbprint.0
    }
}

/// The URL of a time-stamp server: `http://` or `https://`, a host, and no
/// space or control character.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct TimestampUrl(String);

impl TimestampUrl {
    /// Check `url`.
    ///
    /// # Errors
    ///
    /// The rule it breaks, for `flui.toml`'s error.
    pub(crate) fn try_new(url: impl Into<String>) -> Result<Self, String> {
        let url = url.into();
        let host = url
            .strip_prefix("https://")
            .or_else(|| url.strip_prefix("http://"));
        let well_formed = host.is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
            && !url.chars().any(|c| c.is_whitespace() || c.is_control());
        if well_formed {
            Ok(Self(url))
        } else {
            Err(format!(
                "`{}` is not a time-stamp server's URL: `http://` or `https://`, a host, and no \
                 space",
                url.escape_debug()
            ))
        }
    }
}

impl TryFrom<String> for TimestampUrl {
    type Error = String;

    fn try_from(url: String) -> Result<Self, String> {
        Self::try_new(url)
    }
}

impl From<TimestampUrl> for String {
    fn from(url: TimestampUrl) -> Self {
        url.0
    }
}

/// A `.pfx` file's password. Its `Debug` shows nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Password(OsString);

impl fmt::Debug for Password {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Password(..)")
    }
}

impl Password {
    pub(super) fn as_os_str(&self) -> &std::ffi::OsStr {
        &self.0
    }
}

/// The key a package is signed with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SigningKey {
    /// A `.pfx` file and its password.
    File {
        certificate: PathBuf,
        password: Password,
    },
    /// A certificate in the user's store, by its thumbprint.
    Store(Thumbprint),
}

/// How `signtool` signs a package, decided before the build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Signer {
    pub(crate) key: SigningKey,
    pub(crate) timestamp: Option<TimestampUrl>,
}

impl Signer {
    /// The signer `signing` (`flui.toml`'s `[signing.windows]`, its
    /// certificate relative to `project_dir`) names; `windows_host` says
    /// whether `signtool` can run here, and `env` reads an environment
    /// variable (one set to an empty string counts as unset). `None` when
    /// no certificate or thumbprint is named.
    ///
    /// # Errors
    ///
    /// A certificate and a thumbprint both named, a time-stamp server
    /// without either, a key without a publisher, a key on a host other
    /// than Windows, a certificate that is not a file or whose password is
    /// not in the environment.
    pub(crate) fn resolve(
        signing: Option<&WindowsSigning>,
        project_dir: &Path,
        windows_host: bool,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Option<Self>, Error> {
        let Some(signing) = signing else {
            return Ok(None);
        };
        let named = match (&signing.certificate, &signing.thumbprint) {
            (Some(_), Some(_)) => return Err(Error::CertificateAndThumbprint),
            (None, None) if signing.timestamp_url.is_some() => {
                return Err(Error::TimestampWithoutKey);
            }
            (None, None) => return Ok(None),
            (Some(certificate), None) => NamedKey::File(certificate),
            (None, Some(thumbprint)) => NamedKey::Store(thumbprint),
        };
        if signing.publisher.is_none() {
            return Err(Error::CertificateWithoutPublisher);
        }
        if !windows_host {
            return Err(Error::SigningNeedsWindows);
        }
        let key = match named {
            NamedKey::File(certificate) => {
                let certificate = project_dir.join(certificate);
                if !certificate.is_file() {
                    return Err(Error::CertificateMissing { certificate });
                }
                let password = env(CERTIFICATE_PASSWORD_ENV)
                    .filter(|password| !password.is_empty())
                    .ok_or(Error::PasswordUnset)?;
                SigningKey::File {
                    certificate,
                    password: Password(password),
                }
            }
            NamedKey::Store(thumbprint) => SigningKey::Store(thumbprint.clone()),
        };
        Ok(Some(Self {
            key,
            timestamp: signing.timestamp_url.clone(),
        }))
    }

    /// The password `signtool` is given, which no message shows.
    pub(super) fn password(&self) -> Option<&Password> {
        match &self.key {
            SigningKey::File { password, .. } => Some(password),
            SigningKey::Store(_) => None,
        }
    }

    /// `signtool`'s arguments that sign `package`, and the same with the
    /// password replaced by the name of the variable that holds it, for a
    /// message.
    pub(super) fn signtool_args(&self, package: &Path) -> (Vec<OsString>, Vec<OsString>) {
        let mut args: Vec<OsString> = ["sign", "/fd", "SHA256"].map(OsString::from).to_vec();
        if let Some(timestamp) = &self.timestamp {
            args.extend([
                OsString::from("/tr"),
                OsString::from(&timestamp.0),
                OsString::from("/td"),
                OsString::from("SHA256"),
            ]);
        }
        let mut shown = args.clone();
        match &self.key {
            SigningKey::File {
                certificate,
                password,
            } => {
                for list in [&mut args, &mut shown] {
                    list.extend([
                        OsString::from("/f"),
                        certificate.as_os_str().to_owned(),
                        OsString::from("/p"),
                    ]);
                }
                args.push(password.0.clone());
                shown.push(OsString::from(format!("%{CERTIFICATE_PASSWORD_ENV}%")));
            }
            SigningKey::Store(thumbprint) => {
                for list in [&mut args, &mut shown] {
                    list.extend([OsString::from("/sha1"), OsString::from(&thumbprint.0)]);
                }
            }
        }
        for list in [&mut args, &mut shown] {
            list.push(package.as_os_str().to_owned());
        }
        (args, shown)
    }
}

/// The key `[signing.windows]` names, before it is checked.
enum NamedKey<'a> {
    File(&'a PathBuf),
    Store(&'a Thumbprint),
}
