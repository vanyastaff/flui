//! What `[signing.apple]` names for `codesign` and the profile checks: the
//! certificate that signs, and the team it belongs to.

use std::fmt;

use serde::{Deserialize, Serialize};

/// The hex digits of a certificate's SHA-1 hash, as `security find-identity`
/// lists it.
const SHA1_DIGITS: usize = 40;

/// The most characters a certificate's common name is taken with.
const MAX_NAME_CHARS: usize = 256;

/// The characters of a Team ID.
const TEAM_ID_CHARS: usize = 10;

/// The certificate `codesign --sign` takes: one in the keychain, named by
/// its SHA-1 hash or its common name (`Apple Development: Jane Doe
/// (ABCDE12345)`), or `-`, an ad hoc signature, which names no certificate
/// and no team. The keychain holds the key, so no password is named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) enum SigningIdentity {
    /// `-`: an ad hoc signature.
    AdHoc,
    /// A certificate in the keychain, by its SHA-1 hash or its common name.
    Certificate(String),
}

impl SigningIdentity {
    /// Check `identity`.
    ///
    /// # Errors
    ///
    /// The rule it breaks, naming the key, for `flui.toml`'s error.
    pub(crate) fn try_new(identity: impl Into<String>) -> Result<Self, String> {
        let identity = identity.into();
        if identity == "-" {
            return Ok(Self::AdHoc);
        }
        let hash = identity.len() == SHA1_DIGITS && identity.chars().all(|c| c.is_ascii_hexdigit());
        let name = !identity.is_empty()
            && identity.chars().count() <= MAX_NAME_CHARS
            && identity.trim() == identity
            && !identity.starts_with('-')
            && !identity.chars().any(char::is_control);
        if hash || name {
            Ok(Self::Certificate(identity))
        } else {
            Err(format!(
                "[signing.apple] identity `{}` is not a signing identity: `-` for an ad hoc \
                 signature, or a certificate in the keychain by its SHA-1 hash ({SHA1_DIGITS} hex \
                 digits) or its common name (at most {MAX_NAME_CHARS} characters, no control \
                 character, no space at either end, not starting with `-`)",
                identity.escape_debug()
            ))
        }
    }

    /// What `codesign --sign` is given.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        match self {
            Self::AdHoc => "-",
            Self::Certificate(name) => name,
        }
    }
}

impl TryFrom<String> for SigningIdentity {
    type Error = String;

    fn try_from(identity: String) -> Result<Self, String> {
        Self::try_new(identity)
    }
}

impl From<SigningIdentity> for String {
    fn from(identity: SigningIdentity) -> Self {
        identity.as_str().to_owned()
    }
}

/// A Team ID: the ten capitals and digits Apple names a developer team by,
/// the prefix of the application identifiers it signs (`ABCDE12345`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct TeamId(String);

impl TeamId {
    /// Check `team`.
    ///
    /// # Errors
    ///
    /// The rule it breaks, naming the key, for `flui.toml`'s error.
    pub(crate) fn try_new(team: impl Into<String>) -> Result<Self, String> {
        let team = team.into();
        if Self::is_team_id(&team) {
            Ok(Self(team))
        } else {
            Err(format!(
                "[signing.apple] team `{}` is not a Team ID: {TEAM_ID_CHARS} capital letters and \
                 digits, as the developer account's membership details show it",
                team.escape_debug()
            ))
        }
    }

    /// Whether `team` has the form of a Team ID.
    #[must_use]
    pub(crate) fn is_team_id(team: &str) -> bool {
        team.len() == TEAM_ID_CHARS
            && team
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    }

    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for TeamId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl TryFrom<String> for TeamId {
    type Error = String;

    fn try_from(team: String) -> Result<Self, String> {
        Self::try_new(team)
    }
}

impl From<TeamId> for String {
    fn from(team: TeamId) -> Self {
        team.0
    }
}

#[cfg(test)]
mod tests {
    use super::{SigningIdentity, TeamId};

    /// An identity is `-`, a certificate's SHA-1 hash or its common name; a
    /// value `codesign` would read otherwise is refused naming the key.
    #[test]
    fn an_identity_is_ad_hoc_a_hash_or_a_common_name() {
        let hash = "0123456789ABCDEFabcdef0123456789ABCDEF01";
        let cases = [
            ("-", Some(SigningIdentity::AdHoc)),
            (hash, Some(SigningIdentity::Certificate(hash.to_owned()))),
            (
                "Apple Development: Jane Doe (ABCDE12345)",
                Some(SigningIdentity::Certificate(
                    "Apple Development: Jane Doe (ABCDE12345)".to_owned(),
                )),
            ),
            ("", None),
            (" Apple Development", None),
            ("Apple Development ", None),
            ("--deep", None),
            ("Apple\nDevelopment", None),
        ];
        let long = "a".repeat(257);
        let failures: Vec<String> = cases
            .iter()
            .map(|(identity, expected)| (*identity, expected.clone()))
            .chain([(long.as_str(), None)])
            .filter_map(|(identity, expected)| {
                let found = SigningIdentity::try_new(identity);
                match (&found, &expected) {
                    (Ok(found), Some(expected)) if found == expected => None,
                    (Err(message), None) if message.contains("[signing.apple] identity") => None,
                    _ => Some(format!("{identity:?}: {found:?}")),
                }
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
        assert_eq!(SigningIdentity::AdHoc.as_str(), "-");
    }

    /// A Team ID is ten capitals and digits; anything else is refused naming
    /// the key.
    #[test]
    fn a_team_id_is_ten_capitals_and_digits() {
        for (team, accepted) in [
            ("ABCDE12345", true),
            ("0123456789", true),
            ("abcde12345", false),
            ("ABCDE1234", false),
            ("ABCDE123456", false),
            ("ABCDE-1234", false),
            ("", false),
        ] {
            let found = TeamId::try_new(team);
            assert_eq!(found.is_ok(), accepted, "{team}: {found:?}");
            if let Err(message) = found {
                assert!(message.contains("[signing.apple] team"), "{message}");
            }
        }
    }
}
