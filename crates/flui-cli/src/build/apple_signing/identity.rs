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

/// A value `[signing.apple]` cannot sign with, for `flui.toml`'s error.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ValueError {
    /// `identity` is neither `-`, a SHA-1 hash nor a common name `codesign`
    /// reads as one.
    #[error(
        "[signing.apple] identity `{}` is not a signing identity: `-` for an ad hoc signature, or \
         a certificate in the keychain by its SHA-1 hash ({SHA1_DIGITS} hex digits) or its \
         common name (at most {MAX_NAME_CHARS} characters, no control character, no space at \
         either end, not starting with `-`)",
        .0.escape_debug()
    )]
    Identity(String),
    /// `team` is not ten capitals and digits.
    #[error(
        "[signing.apple] team `{}` is not a Team ID: {TEAM_ID_CHARS} capital letters and digits, \
         as the developer account's membership details show it",
        .0.escape_debug()
    )]
    Team(String),
}

/// The certificate `codesign --sign` takes: one in the keychain, named by
/// its SHA-1 hash or its common name (`Apple Development: Jane Doe
/// (ABCDE12345)`), or `-`, an ad hoc signature, which names no certificate
/// and no team. The keychain holds the key, so no password is named.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) enum Identity {
    /// `-`: an ad hoc signature.
    AdHoc,
    /// A certificate in the keychain, by its SHA-1 hash or its common name.
    Certificate(String),
}

impl Identity {
    /// Check `identity`.
    ///
    /// # Errors
    ///
    /// [`ValueError::Identity`] naming the rule it breaks.
    pub(crate) fn try_new(identity: impl Into<String>) -> Result<Self, ValueError> {
        let identity = identity.into();
        if identity == "-" {
            return Ok(Self::AdHoc);
        }
        let name = !identity.is_empty()
            && identity.chars().count() <= MAX_NAME_CHARS
            && identity.trim() == identity
            && !identity.starts_with('-')
            && !identity.chars().any(char::is_control);
        if is_sha1_hex(&identity) || name {
            Ok(Self::Certificate(identity))
        } else {
            Err(ValueError::Identity(identity))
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

    /// The certificate's SHA-1 hash, upper-case, when the identity names it
    /// by its hash.
    #[must_use]
    pub(crate) fn sha1(&self) -> Option<String> {
        match self {
            Self::Certificate(name) if is_sha1_hex(name) => Some(name.to_ascii_uppercase()),
            _ => None,
        }
    }

    /// The Team ID a common name ends with in parentheses, as Apple names a
    /// development or distribution certificate (`Apple Development: Jane
    /// Doe (ABCDE12345)`); `None` for a hash, `-` or another name.
    #[must_use]
    pub(crate) fn named_team(&self) -> Option<&str> {
        let Self::Certificate(name) = self else {
            return None;
        };
        let team = name.strip_suffix(')')?.rsplit_once('(')?.1;
        (!is_sha1_hex(name) && TeamId::is_team_id(team)).then_some(team)
    }
}

/// Whether `text` is a SHA-1 hash in hex.
fn is_sha1_hex(text: &str) -> bool {
    text.len() == SHA1_DIGITS && text.chars().all(|c| c.is_ascii_hexdigit())
}

impl TryFrom<String> for Identity {
    type Error = ValueError;

    fn try_from(identity: String) -> Result<Self, ValueError> {
        Self::try_new(identity)
    }
}

impl From<Identity> for String {
    fn from(identity: Identity) -> Self {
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
    /// [`ValueError::Team`] when it is not ten capitals and digits.
    pub(crate) fn try_new(team: impl Into<String>) -> Result<Self, ValueError> {
        let team = team.into();
        if Self::is_team_id(&team) {
            Ok(Self(team))
        } else {
            Err(ValueError::Team(team))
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
    type Error = ValueError;

    fn try_from(team: String) -> Result<Self, ValueError> {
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
    use super::{Identity, TeamId};

    /// An identity is `-`, a certificate's SHA-1 hash or its common name; a
    /// value `codesign` would read otherwise is refused naming the key.
    #[test]
    fn an_identity_is_ad_hoc_a_hash_or_a_common_name() {
        let hash = "0123456789ABCDEFabcdef0123456789ABCDEF01";
        let cases = [
            ("-", Some(Identity::AdHoc)),
            (hash, Some(Identity::Certificate(hash.to_owned()))),
            (
                "Apple Development: Jane Doe (ABCDE12345)",
                Some(Identity::Certificate(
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
                let found = Identity::try_new(identity);
                match (&found, &expected) {
                    (Ok(found), Some(expected)) if found == expected => None,
                    (Err(error), None)
                        if error.to_string().contains("[signing.apple] identity") =>
                    {
                        None
                    }
                    _ => Some(format!("{identity:?}: {found:?}")),
                }
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
        assert_eq!(Identity::AdHoc.as_str(), "-");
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
            if let Err(error) = found {
                assert!(
                    error.to_string().contains("[signing.apple] team"),
                    "{error}"
                );
            }
        }
    }

    /// A hash identity gives its SHA-1 upper-case and no team; a common
    /// name ending in a Team ID in parentheses gives that team and no hash;
    /// `-` and any other name give neither.
    #[test]
    fn an_identity_names_its_hash_or_its_team() {
        let identity = |text: &str| Identity::try_new(text).expect("an identity");
        let hash = "0123456789abcdef0123456789ABCDEF01234567";
        for (text, sha1, team) in [
            (hash, Some("0123456789ABCDEF0123456789ABCDEF01234567"), None),
            (
                "Apple Development: Jane Doe (ABCDE12345)",
                None,
                Some("ABCDE12345"),
            ),
            ("Apple Development: Jane Doe (abcde12345)", None, None),
            ("Apple Development: Jane Doe", None, None),
            ("-", None, None),
        ] {
            let found = identity(text);
            assert_eq!(found.sha1().as_deref(), sha1, "{text}");
            assert_eq!(found.named_team(), team, "{text}");
        }
    }
}
