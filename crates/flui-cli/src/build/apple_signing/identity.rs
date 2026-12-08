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
/// (XYZ9876543)`), or `-`, an ad hoc signature, which names no certificate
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

    /// The Team ID a common name ends with in parentheses, for the kinds of
    /// certificate the Developer website issues to a team
    /// ([`TEAM_CERTIFICATE_KINDS`]: `Apple Distribution: Acme Inc
    /// (ABCDE12345)`); `None` for a hash, `-`, a development certificate,
    /// whose parentheses hold the Team Member ID of the person it was issued
    /// to, or another name.
    #[must_use]
    pub(crate) fn named_team(&self) -> Option<&str> {
        let Self::Certificate(name) = self else {
            return None;
        };
        let (kind, _) = name.split_once(": ")?;
        let team = name.strip_suffix(')')?.rsplit_once('(')?.1;
        (!is_sha1_hex(name) && TEAM_CERTIFICATE_KINDS.contains(&kind) && TeamId::is_team_id(team))
            .then_some(team)
    }

    /// The common name `codesign --sign` searches the keychain for; `None`
    /// for `-` and a SHA-1 hash, which name no common name.
    #[must_use]
    pub(crate) fn common_name(&self) -> Option<&str> {
        match self {
            Self::Certificate(name) if !is_sha1_hex(name) => Some(name),
            _ => None,
        }
    }
}

/// The kinds of certificate whose common name ends with the Team ID in
/// parentheses: those the Developer website issues to a team, not to a
/// person in it. "When the Developer website issues a certificate to a
/// team, as opposed to a user in that team, it embeds the Team ID in the
/// Subject > Common Name field", while a certificate issued to a user (an
/// `Apple Development` or `iPhone Developer` one) embeds the Team Member ID
/// there; the Team ID of either is its Organisational Unit ("Code Signing
/// Identifiers Explained", <https://developer.apple.com/forums/thread/811970>;
/// TN3161, "For code signing certificates, Apple places the developer's
/// Team ID into the subject's Organization Unit (OU) field",
/// <https://developer.apple.com/documentation/technotes/tn3161-inside-code-signing-certificates>).
/// "Development certificates belong to individuals", "Distribution
/// certificates belong to the team" ("Certificate types",
/// <https://developer.apple.com/help/account/reference/certificate-types>).
/// A team kind left out of this list (Mac App Distribution) is only not
/// compared.
const TEAM_CERTIFICATE_KINDS: &[&str] = &[
    "Apple Distribution",
    "iPhone Distribution",
    "Developer ID Application",
];

/// A code-signing identity in the keychain, as `security find-identity -v
/// -p codesigning` lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct KeychainIdentity {
    /// Its certificate's SHA-1 hash, upper-case.
    pub(crate) sha1: String,
    /// Its certificate's common name.
    pub(crate) name: String,
}

/// The identities `security find-identity -v -p codesigning` lists in
/// `output`, one per line: `  1) <40 hex digits> "<common name>"`. Any
/// other line (the count at the end) is no identity.
#[must_use]
pub(crate) fn keychain_identities(output: &str) -> Vec<KeychainIdentity> {
    output
        .lines()
        .filter_map(|line| {
            let (index, rest) = line.trim_start().split_once(") ")?;
            if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
                return None;
            }
            let (sha1, name) = rest.split_once(' ')?;
            let name = name.trim_end().strip_prefix('"')?.strip_suffix('"')?;
            is_sha1_hex(sha1).then(|| KeychainIdentity {
                sha1: sha1.to_ascii_uppercase(),
                name: name.to_owned(),
            })
        })
        .collect()
}

/// Why a common name selects no one certificate of the keychain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NameMatch {
    /// No valid code-signing identity's common name contains it.
    None,
    /// Several certificates match it, none of them exactly or more than one
    /// exactly: each by its common name and hash.
    Several(Vec<String>),
}

/// The SHA-1 of the certificate `codesign --sign <name>` signs with among
/// `identities`, by the rule of codesign(1): "the identity is located by
/// searching all keychains for a certificate whose subject common name
/// (only) contains the identity string given. If there are multiple
/// matches, the operation fails and no signing is performed; however, an
/// exact match is preferred over a partial match. These comparisons are
/// case sensitive. Multiple instances of the exactly same certificate in
/// multiple keychains are tolerated as harmless." An identity preference
/// of that name, which codesign consults first, is not read.
///
/// # Errors
///
/// [`NameMatch`] when no certificate or several match.
pub(crate) fn certificate_named<'a>(
    name: &str,
    identities: &'a [KeychainIdentity],
) -> Result<&'a str, NameMatch> {
    let containing: Vec<&KeychainIdentity> = identities
        .iter()
        .filter(|identity| identity.name.contains(name))
        .collect();
    let exact: Vec<&KeychainIdentity> = containing
        .iter()
        .copied()
        .filter(|identity| identity.name == name)
        .collect();
    let mut chosen = if exact.is_empty() { containing } else { exact };
    chosen.sort_by(|one, other| one.sha1.cmp(&other.sha1));
    chosen.dedup_by(|one, other| one.sha1 == other.sha1);
    match chosen.as_slice() {
        [] => Err(NameMatch::None),
        [one] => Ok(&one.sha1),
        several => Err(NameMatch::Several(
            several
                .iter()
                .map(|identity| format!("{} ({})", identity.name, identity.sha1))
                .collect(),
        )),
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
    use super::{
        Identity, KeychainIdentity, NameMatch, TeamId, certificate_named, keychain_identities,
    };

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

    /// A hash identity gives its SHA-1 upper-case and no team; the common
    /// name of a certificate issued to a team (distribution, Developer ID)
    /// gives the Team ID in its parentheses, while a development
    /// certificate's parentheses hold a person's Team Member ID and give no
    /// team; `-` and any other name give neither.
    #[test]
    fn an_identity_names_its_hash_or_its_team() {
        let identity = |text: &str| Identity::try_new(text).expect("an identity");
        let hash = "0123456789abcdef0123456789ABCDEF01234567";
        for (text, sha1, team) in [
            (hash, Some("0123456789ABCDEF0123456789ABCDEF01234567"), None),
            (
                "Apple Distribution: Acme Inc (ABCDE12345)",
                None,
                Some("ABCDE12345"),
            ),
            (
                "iPhone Distribution: Acme Inc (ABCDE12345)",
                None,
                Some("ABCDE12345"),
            ),
            (
                "Developer ID Application: Acme Inc (ABCDE12345)",
                None,
                Some("ABCDE12345"),
            ),
            ("Apple Development: Jane Doe (ABCDE12345)", None, None),
            ("iPhone Developer: Jane Doe (ABCDE12345)", None, None),
            ("Apple Distribution: Acme Inc (abcde12345)", None, None),
            ("Apple Distribution: Acme Inc", None, None),
            ("Apple Distribution (ABCDE12345)", None, None),
            ("-", None, None),
        ] {
            let found = identity(text);
            assert_eq!(found.sha1().as_deref(), sha1, "{text}");
            assert_eq!(found.named_team(), team, "{text}");
        }
        assert_eq!(identity(hash).common_name(), None);
        assert_eq!(Identity::AdHoc.common_name(), None);
        assert_eq!(
            identity("Apple Development: Jane Doe (ABCDE12345)").common_name(),
            Some("Apple Development: Jane Doe (ABCDE12345)")
        );
    }

    /// `security find-identity -v -p codesigning` lists each identity as an
    /// index, the certificate's hash and its quoted common name; the count
    /// line and anything else list none.
    #[test]
    fn the_keychain_identities_are_read_from_find_identity() {
        let output = "  1) 8CEF1273B13E1C6E7F6E73EBBEF42278F0D88C97 \"Apple Development: Jane \
                      Doe (XYZ9876543)\"\n  2) adc03b244f4c1018384dcaffc920f26136f6b59b \
                      \"Developer ID Application: Acme \"Inc\" (ABCDE12345)\"\n  \
                      3) NOTAHASH \"Broken\"\n     2 valid identities found\n";
        assert_eq!(
            keychain_identities(output),
            vec![
                KeychainIdentity {
                    sha1: "8CEF1273B13E1C6E7F6E73EBBEF42278F0D88C97".to_owned(),
                    name: "Apple Development: Jane Doe (XYZ9876543)".to_owned(),
                },
                KeychainIdentity {
                    sha1: "ADC03B244F4C1018384DCAFFC920F26136F6B59B".to_owned(),
                    name: "Developer ID Application: Acme \"Inc\" (ABCDE12345)".to_owned(),
                },
            ]
        );
        assert_eq!(
            keychain_identities("     0 valid identities found\n"),
            vec![]
        );
    }

    /// A common name selects the one certificate whose common name contains
    /// it, case-sensitive, an exact match before a partial one, the same
    /// certificate listed twice once; none or several are refused, as
    /// `codesign` refuses them.
    #[test]
    fn a_common_name_selects_one_certificate_as_codesign_does() {
        let identity = |sha1: char, name: &str| KeychainIdentity {
            sha1: sha1.to_string().repeat(40),
            name: name.to_owned(),
        };
        let keychain = vec![
            identity('A', "Apple Development: Jane Doe (XYZ9876543)"),
            identity('B', "Apple Distribution: Acme Inc (ABCDE12345)"),
            identity('C', "Apple Distribution: Acme Inc (ABCDE12345) 2"),
            identity('D', "Developer ID Application: Acme Inc (ABCDE12345)"),
            identity('D', "Developer ID Application: Acme Inc (ABCDE12345)"),
        ];
        let a = "A".repeat(40);
        let b = "B".repeat(40);
        let d = "D".repeat(40);
        for (name, expected) in [
            ("Apple Development", Ok(a.as_str())),
            ("Apple Distribution: Acme Inc (ABCDE12345)", Ok(b.as_str())),
            ("Developer ID Application", Ok(d.as_str())),
            (
                "Apple Distribution",
                Err(NameMatch::Several(vec![
                    format!("Apple Distribution: Acme Inc (ABCDE12345) ({b})"),
                    format!(
                        "Apple Distribution: Acme Inc (ABCDE12345) 2 ({})",
                        "C".repeat(40)
                    ),
                ])),
            ),
            ("apple development", Err(NameMatch::None)),
            ("Mac Developer", Err(NameMatch::None)),
        ] {
            assert_eq!(certificate_named(name, &keychain), expected, "{name}");
        }
    }
}
