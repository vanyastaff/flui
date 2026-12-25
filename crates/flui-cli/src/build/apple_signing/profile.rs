//! A provisioning profile, read from the property list `security cms -D`
//! decodes from it, and the checks that it allows what a bundle claims.
//!
//! The keys read are those TN3125 ("Inside Code Signing: Provisioning
//! Profiles",
//! <https://developer.apple.com/documentation/technotes/tn3125-inside-code-signing-provisioning-profiles>)
//! names: `Platform`, `TeamIdentifier`, `DeveloperCertificates` (the DER of
//! each certificate that may sign with the profile), `ExpirationDate` and
//! the `Entitlements` allowlist, in which a value may be `*` or end in `*` (a
//! wildcard App ID, `ABCDE12345.*`). "Every entitlement claimed by the app
//! must be in the profile's allowlist but the reverse isn't true", so each
//! claim is checked here before `codesign` runs, and a missing capability is
//! named instead of surfacing later as a bundle the device refuses.

use std::fmt;
use std::time::SystemTime;

use sha1::{Digest as _, Sha1};

use super::TeamId;
use super::entitlements::{
    ASSOCIATED_DOMAINS, Claim, Entitlements, application_identifier_key, get_task_allow_key,
};
use crate::build::apple_opening::ApplePlatform;

/// Why a profile does not allow a bundle to be signed with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// The decoded bytes are not a profile's property list.
    Malformed(String),
    /// The profile is for other platforms.
    OtherPlatform {
        wanted: &'static str,
        listed: Vec<String>,
    },
    /// The profile belongs to another team.
    OtherTeam { team: TeamId, listed: Vec<String> },
    /// The certificate that signs, by its SHA-1 hash, is not among the
    /// profile's `DeveloperCertificates`.
    CertificateNotListed { sha1: String, listed: Vec<String> },
    /// The profile's App ID does not cover the bundle.
    AppIdMismatch { profile: String, wanted: String },
    /// The profile has expired.
    Expired { on: String },
    /// The profile allows no value of an entitlement the bundle claims.
    MissingEntitlement { key: &'static str },
    /// The profile allows other values of an entitlement than the bundle
    /// claims.
    ValueNotAllowed { key: &'static str, value: String },
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(reason) => write!(formatter, "is not a provisioning profile: {reason}"),
            Self::OtherPlatform { wanted, listed } => {
                write!(formatter, "is for {}, not {wanted}", listed_or_none(listed))
            }
            Self::OtherTeam { team, listed } => write!(
                formatter,
                "belongs to team {}, not to [signing.apple] team {team}",
                listed_or_none(listed)
            ),
            Self::CertificateNotListed { sha1, listed } => write!(
                formatter,
                "does not list the certificate [signing.apple] identity names: the SHA-1 {sha1} \
                 is not the hash of any of its `DeveloperCertificates` ({}); download the \
                 profile again with this certificate selected",
                listed_or_none(listed)
            ),
            Self::AppIdMismatch { profile, wanted } => write!(
                formatter,
                "is for the App ID {profile}, which does not cover {wanted}; download the \
                 profile of an App ID with this bundle identifier"
            ),
            Self::Expired { on } => write!(
                formatter,
                "expired on {on}; download it again from the developer account"
            ),
            Self::MissingEntitlement { key } if *key == ASSOCIATED_DOMAINS => write!(
                formatter,
                "does not allow `{key}`: its App ID lacks the Associated Domains capability, which \
                 the application's associated domains need; turn the capability on for the App \
                 ID in the developer account and download the profile again"
            ),
            Self::MissingEntitlement { key } => write!(
                formatter,
                "does not allow `{key}`, which the bundle claims; turn the capability on for the \
                 App ID in the developer account and download the profile again"
            ),
            Self::ValueNotAllowed { key, value } => write!(
                formatter,
                "does not allow `{key}` = {value}, which the bundle claims; download a profile \
                 whose App ID allows it"
            ),
        }
    }
}

fn listed_or_none(listed: &[String]) -> String {
    if listed.is_empty() {
        "none".to_owned()
    } else {
        listed.join(", ")
    }
}

/// What a provisioning profile states that the signing reads.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ProvisioningProfile {
    /// `Platform`: `iOS`, `OSX`, and the other platforms it covers.
    platforms: Vec<String>,
    /// `TeamIdentifier`.
    teams: Vec<String>,
    /// The upper-case SHA-1 hash of each of `DeveloperCertificates`, the
    /// form `security find-identity` names a certificate by.
    certificates: Vec<String>,
    /// The App ID the profile's entitlements name, possibly a wildcard.
    application_identifier: String,
    /// `ExpirationDate`.
    expires: plist::Date,
    /// `ProvisionedDevices`: whether the profile lists the devices that run
    /// what it signs, as a development and an ad hoc one do.
    lists_devices: bool,
    /// `ProvisionsAllDevices`: whether any device runs what it signs, an
    /// enterprise's own applications.
    all_devices: bool,
    /// `Entitlements`: the allowlist of what a bundle may claim.
    entitlements: plist::Dictionary,
}

impl ProvisioningProfile {
    /// The profile whose decoded property list is `bytes`, for a bundle of
    /// `platform`.
    ///
    /// # Errors
    ///
    /// [`Refusal::Malformed`] when `bytes` is not a property list holding a
    /// profile's keys: `Platform` and `TeamIdentifier` each a non-empty
    /// array of strings, `DeveloperCertificates` an array of data,
    /// `ExpirationDate` a date, and `Entitlements` a dictionary naming the
    /// platform's App ID as `<prefix>.<bundle identifier>`.
    pub(crate) fn try_new(bytes: &[u8], platform: ApplePlatform) -> Result<Self, Refusal> {
        let value = plist::Value::from_reader(std::io::Cursor::new(bytes))
            .map_err(|error| Refusal::Malformed(error.to_string()))?;
        let top = value
            .into_dictionary()
            .ok_or_else(|| Refusal::Malformed("its top level is not a dictionary".to_owned()))?;
        let array = |key: &str| -> Result<&Vec<plist::Value>, Refusal> {
            top.get(key)
                .and_then(plist::Value::as_array)
                .ok_or_else(|| Refusal::Malformed(format!("it has no `{key}` array")))
        };
        let strings = |key: &str| -> Result<Vec<String>, Refusal> {
            let items = array(key)?
                .iter()
                .map(|item| item.as_string().map(str::to_owned))
                .collect::<Option<Vec<String>>>()
                .ok_or_else(|| {
                    Refusal::Malformed(format!("its `{key}` holds an entry that is not a string"))
                })?;
            if items.is_empty() {
                return Err(Refusal::Malformed(format!("its `{key}` is empty")));
            }
            Ok(items)
        };
        let platforms = strings("Platform")?;
        let teams = strings("TeamIdentifier")?;
        let certificates = array("DeveloperCertificates")?
            .iter()
            .map(|item| item.as_data().map(sha1_hex))
            .collect::<Option<Vec<String>>>()
            .ok_or_else(|| {
                Refusal::Malformed(
                    "its `DeveloperCertificates` holds an entry that is not data".to_owned(),
                )
            })?;
        let expires = top
            .get("ExpirationDate")
            .and_then(plist::Value::as_date)
            .ok_or_else(|| Refusal::Malformed("it has no `ExpirationDate` date".to_owned()))?;
        let entitlements = top
            .get("Entitlements")
            .and_then(plist::Value::as_dictionary)
            .cloned()
            .ok_or_else(|| Refusal::Malformed("it has no `Entitlements` dictionary".to_owned()))?;
        let key = application_identifier_key(platform);
        let application_identifier = entitlements
            .get(key)
            .and_then(plist::Value::as_string)
            .map(str::to_owned)
            .ok_or_else(|| Refusal::Malformed(format!("its entitlements name no `{key}`")))?;
        if !application_identifier
            .split_once('.')
            .is_some_and(|(prefix, rest)| !prefix.is_empty() && !rest.is_empty())
        {
            return Err(Refusal::Malformed(format!(
                "its `{key}` {} is not `<prefix>.<bundle identifier>`",
                application_identifier.escape_debug()
            )));
        }
        Ok(Self {
            platforms,
            teams,
            certificates,
            application_identifier,
            expires,
            lists_devices: top.contains_key("ProvisionedDevices"),
            all_devices: top
                .get("ProvisionsAllDevices")
                .and_then(plist::Value::as_boolean)
                .unwrap_or(false),
            entitlements,
        })
    }

    /// The App ID prefix the profile's App ID is under: the part before its
    /// first dot, which a bundle's App ID entitlement takes and an
    /// `apple-app-site-association` names the application by.
    #[must_use]
    pub(crate) fn app_id_prefix(&self) -> &str {
        self.application_identifier
            .split_once('.')
            .map_or(self.application_identifier.as_str(), |(prefix, _)| prefix)
    }

    /// Whether the App Store takes what this profile signs: it names no
    /// device, neither one by one nor all of them.
    #[must_use]
    pub(crate) fn is_for_the_app_store(&self) -> bool {
        !self.lists_devices && !self.all_devices
    }

    /// The profile's own `get-task-allow` on `platform`, which the bundle
    /// copies: `true` in a development profile, `false` in a distribution
    /// one.
    #[must_use]
    pub(crate) fn get_task_allow(&self, platform: ApplePlatform) -> Option<bool> {
        self.entitlements
            .get(get_task_allow_key(platform))
            .and_then(plist::Value::as_boolean)
    }

    /// Whether this profile lets the certificate whose upper-case SHA-1 is
    /// `certificate`, of `team`, sign a bundle of `platform` claiming
    /// `entitlements`, at `now`: the hash is compared with the hash of each
    /// certificate the profile lists, since it lists their DER, not their
    /// names.
    ///
    /// # Errors
    ///
    /// The first [`Refusal`], in the order a person fixes them: the
    /// platform, the team, the certificate, the App ID, the expiry, then
    /// each entitlement.
    pub(crate) fn check(
        &self,
        platform: ApplePlatform,
        team: &TeamId,
        certificate: &str,
        entitlements: &Entitlements,
        now: SystemTime,
    ) -> Result<(), Refusal> {
        let wanted = match platform {
            ApplePlatform::Ios => "iOS",
            ApplePlatform::Macos => "OSX",
        };
        if !self.platforms.iter().any(|listed| listed == wanted) {
            return Err(Refusal::OtherPlatform {
                wanted,
                listed: self.platforms.clone(),
            });
        }
        if !self.teams.iter().any(|listed| listed == team.as_str()) {
            return Err(Refusal::OtherTeam {
                team: team.clone(),
                listed: self.teams.clone(),
            });
        }
        if !self.certificates.iter().any(|listed| listed == certificate) {
            return Err(Refusal::CertificateNotListed {
                sha1: certificate.to_owned(),
                listed: self.certificates.clone(),
            });
        }
        if !matches_pattern(
            &self.application_identifier,
            entitlements.application_identifier(),
        ) {
            return Err(Refusal::AppIdMismatch {
                profile: self.application_identifier.clone(),
                wanted: entitlements.application_identifier().to_owned(),
            });
        }
        if SystemTime::from(self.expires) <= now {
            return Err(Refusal::Expired {
                on: self.expires.to_xml_format(),
            });
        }
        for (key, claim) in entitlements.claims() {
            let Some(allowed) = self.entitlements.get(key) else {
                if claim == Claim::Flag(false) {
                    continue;
                }
                return Err(Refusal::MissingEntitlement { key });
            };
            if let Some(value) = refused_value(allowed, &claim) {
                return Err(Refusal::ValueNotAllowed { key, value });
            }
        }
        Ok(())
    }
}

/// The upper-case hex SHA-1 of `bytes`.
fn sha1_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha1::digest(bytes)
        .iter()
        .fold(String::with_capacity(40), |mut hex, byte| {
            write!(hex, "{byte:02X}").expect("BUG: writing to a String does not fail");
            hex
        })
}

/// The first value of `claim` the profile's `allowed` does not allow,
/// `None` when it allows all of them. A Boolean allows a flag it does not
/// forbid and no other claim; a string or the strings of an array are
/// patterns, an entry of another type allowing nothing; any other value
/// allows no claim but a `false` flag.
fn refused_value(allowed: &plist::Value, claim: &Claim) -> Option<String> {
    let patterns: Vec<&str> = match allowed {
        plist::Value::String(pattern) => vec![pattern.as_str()],
        plist::Value::Array(items) => items.iter().filter_map(plist::Value::as_string).collect(),
        plist::Value::Boolean(granted) => {
            return match claim {
                Claim::Flag(flag) if !flag || *granted => None,
                Claim::Flag(flag) => Some(flag.to_string()),
                Claim::Text(text) => Some(text.clone()),
                Claim::List(items) => Some(items.join(", ")),
            };
        }
        _ => Vec::new(),
    };
    let allows = |value: &str| {
        patterns
            .iter()
            .any(|pattern| matches_pattern(pattern, value))
    };
    match claim {
        Claim::Text(text) => (!allows(text)).then(|| text.clone()),
        Claim::List(items) => items.iter().find(|item| !allows(item)).cloned(),
        Claim::Flag(flag) => (*flag).then(|| flag.to_string()),
    }
}

/// Whether a profile's `pattern` allows `value`: equal, or a pattern ending
/// in `*` whose stem begins `value` (`*` alone allows every value).
fn matches_pattern(pattern: &str, value: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(stem) => value.starts_with(stem),
        None => pattern == value,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::{ProvisioningProfile, Refusal, refused_value};
    use crate::build::apple_opening::ApplePlatform;
    use crate::build::apple_signing::TeamId;
    use crate::build::apple_signing::entitlements::Claim;
    use crate::build::apple_signing::entitlements::Entitlements;
    use crate::build::apple_signing::testing::CERTIFICATE_SHA1;
    use crate::build::apple_signing::testing::{ASSOCIATED_DOMAINS_ANY, profile_plist};
    use crate::declarations::Declarations;

    /// 2026-01-01T00:00:00Z.
    const NOW: Duration = Duration::from_hours(490_896);

    /// One row of the profile table: its label, the decoded profile, the
    /// signing team, the declarations, and the copied `get-task-allow` or
    /// the refusal.
    type Case<'a> = (
        &'a str,
        String,
        &'a str,
        &'a Declarations,
        Result<Option<bool>, Refusal>,
    );

    fn ios_profile(app_id: &str, expires: &str, entitlements: &str) -> String {
        profile_plist(ApplePlatform::Ios, app_id, expires, entitlements)
    }

    const DOMAINS_ANY: &str = ASSOCIATED_DOMAINS_ANY;

    fn team(team: &str) -> TeamId {
        TeamId::try_new(team).expect("a Team ID")
    }

    fn with_domains() -> Declarations {
        Declarations::of_table(
            "notes",
            "schema = 3\nassociated-domains = [\"notes.example.com\"]\n",
        )
    }

    /// The checks of `profile` for `com.example.notes` signed by `signer`,
    /// claiming the domains `declarations` declares and the profile's own
    /// `get-task-allow`.
    fn check(
        profile: &str,
        signer: &str,
        declarations: &Declarations,
    ) -> Result<Option<bool>, Refusal> {
        check_on(
            ApplePlatform::Ios,
            profile,
            signer,
            CERTIFICATE_SHA1,
            declarations,
            SystemTime::UNIX_EPOCH + NOW,
        )
    }

    /// The checks of `profile` for a bundle `com.example.notes` of
    /// `platform` signed by the certificate of hash `certificate`, of team
    /// `signer`, at `now`.
    fn check_on(
        platform: ApplePlatform,
        profile: &str,
        signer: &str,
        certificate: &str,
        declarations: &Declarations,
        now: SystemTime,
    ) -> Result<Option<bool>, Refusal> {
        let profile = ProvisioningProfile::try_new(profile.as_bytes(), platform)?;
        let get_task_allow = profile.get_task_allow(platform);
        let entitlements = Entitlements::new(
            platform,
            profile.app_id_prefix(),
            "com.example.notes",
            &team(signer),
            get_task_allow,
            declarations,
        );
        profile
            .check(platform, &team(signer), certificate, &entitlements, now)
            .map(|()| get_task_allow)
    }

    /// A profile of the team, for the bundle's App ID or a wildcard over it,
    /// unexpired and allowing every claimed entitlement, signs, its
    /// `get-task-allow` copied; each other profile is refused with what is
    /// wrong in it, before `codesign` runs.
    #[test]
    fn a_profile_signs_only_the_bundle_it_allows() {
        let exact = "ABCDE12345.com.example.notes";
        let future = "2027-01-01T00:00:00Z";
        let none = Declarations::default();
        let domains = with_domains();
        let cases: [Case<'_>; 9] = [
            (
                "the exact App ID",
                ios_profile(exact, future, ""),
                "ABCDE12345",
                &none,
                Ok(Some(true)),
            ),
            (
                "a wildcard App ID",
                ios_profile("ABCDE12345.com.example.*", future, DOMAINS_ANY),
                "ABCDE12345",
                &domains,
                Ok(Some(true)),
            ),
            (
                "a profile listing the domain itself",
                ios_profile(
                    "ABCDE12345.*",
                    future,
                    "\t\t<key>com.apple.developer.associated-domains</key>\n\t\t<array>\n\
                     \t\t\t<string>applinks:notes.example.com</string>\n\t\t</array>\n",
                ),
                "ABCDE12345",
                &domains,
                Ok(Some(true)),
            ),
            (
                "another team",
                ios_profile(exact, future, ""),
                "ZZZZZ99999",
                &none,
                Err(Refusal::OtherTeam {
                    team: team("ZZZZZ99999"),
                    listed: vec!["ABCDE12345".to_owned()],
                }),
            ),
            (
                "another App ID",
                ios_profile("ABCDE12345.com.example.other", future, ""),
                "ABCDE12345",
                &none,
                Err(Refusal::AppIdMismatch {
                    profile: "ABCDE12345.com.example.other".to_owned(),
                    wanted: exact.to_owned(),
                }),
            ),
            (
                "a wildcard over another prefix",
                ios_profile("ABCDE12345.com.other.*", future, ""),
                "ABCDE12345",
                &none,
                Err(Refusal::AppIdMismatch {
                    profile: "ABCDE12345.com.other.*".to_owned(),
                    wanted: exact.to_owned(),
                }),
            ),
            (
                "an expired profile",
                ios_profile(exact, "2025-12-31T23:59:59Z", ""),
                "ABCDE12345",
                &none,
                Err(Refusal::Expired {
                    on: "2025-12-31T23:59:59Z".to_owned(),
                }),
            ),
            (
                "an App ID without the Associated Domains capability",
                ios_profile(exact, future, ""),
                "ABCDE12345",
                &domains,
                Err(Refusal::MissingEntitlement {
                    key: "com.apple.developer.associated-domains",
                }),
            ),
            (
                "a profile listing another domain",
                ios_profile(
                    exact,
                    future,
                    "\t\t<key>com.apple.developer.associated-domains</key>\n\t\t<array>\n\
                     \t\t\t<string>applinks:example.org</string>\n\t\t</array>\n",
                ),
                "ABCDE12345",
                &domains,
                Err(Refusal::ValueNotAllowed {
                    key: "com.apple.developer.associated-domains",
                    value: "applinks:notes.example.com".to_owned(),
                }),
            ),
        ];
        let failures: Vec<String> = cases
            .into_iter()
            .filter_map(|(label, profile, signer, declarations, expected)| {
                let found = check(&profile, signer, declarations);
                (found != expected).then(|| format!("{label}: {found:?}"))
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// A distribution profile's `get-task-allow` of `false` is copied, and a
    /// profile for macOS is refused for an iOS bundle; bytes that are no
    /// profile are refused, naming what is missing.
    #[test]
    fn a_profile_states_its_platform_and_its_debugging() {
        let distribution = ios_profile("ABCDE12345.com.example.notes", "2027-01-01T00:00:00Z", "")
            .replace(
                "<key>get-task-allow</key>\n\t\t<true/>",
                "<key>get-task-allow</key>\n\t\t<false/>",
            );
        assert_eq!(
            check(&distribution, "ABCDE12345", &Declarations::default()),
            Ok(Some(false))
        );
        let macos = ios_profile("ABCDE12345.com.example.notes", "2027-01-01T00:00:00Z", "")
            .replace(
                "<string>iOS</string>\n\t\t<string>xrOS</string>",
                "<string>OSX</string>",
            );
        assert_eq!(
            check(&macos, "ABCDE12345", &Declarations::default()),
            Err(Refusal::OtherPlatform {
                wanted: "iOS",
                listed: vec!["OSX".to_owned()],
            })
        );
        for (bytes, expected) in [
            ("not a plist", "is not a provisioning profile"),
            (
                "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict></dict></plist>",
                "it has no `Platform` array",
            ),
        ] {
            let refused = ProvisioningProfile::try_new(bytes.as_bytes(), ApplePlatform::Ios)
                .expect_err("not a profile");
            assert!(refused.to_string().contains(expected), "{refused}");
        }
        assert!(
            super::Refusal::MissingEntitlement {
                key: "com.apple.developer.associated-domains"
            }
            .to_string()
            .contains("Associated Domains capability")
        );
    }

    /// A certificate signs only with a profile that lists it, compared by
    /// the hash of each certificate's DER; the plan gives the hash
    /// upper-case, whether `identity` names it or the keychain resolves a
    /// common name to it.
    #[test]
    fn a_hash_identity_signs_only_with_a_profile_listing_its_certificate() {
        let profile = ios_profile("ABCDE12345.com.example.notes", "2027-01-01T00:00:00Z", "");
        let at = SystemTime::UNIX_EPOCH + NOW;
        let none = Declarations::default();
        let other = "0123456789ABCDEF0123456789ABCDEF01234567";
        for (label, signer, expected) in [
            ("the listed hash", CERTIFICATE_SHA1, Ok(Some(true))),
            (
                "another hash",
                other,
                Err(Refusal::CertificateNotListed {
                    sha1: other.to_owned(),
                    listed: vec![CERTIFICATE_SHA1.to_owned()],
                }),
            ),
        ] {
            assert_eq!(
                check_on(
                    ApplePlatform::Ios,
                    &profile,
                    "ABCDE12345",
                    signer,
                    &none,
                    at
                ),
                expected,
                "{label}"
            );
        }
        let refused = Refusal::CertificateNotListed {
            sha1: other.to_owned(),
            listed: vec![CERTIFICATE_SHA1.to_owned()],
        }
        .to_string();
        assert!(
            refused.contains(other) && refused.contains(CERTIFICATE_SHA1),
            "{refused}"
        );
    }

    /// A profile expiring exactly at `now` is refused, one expiring a second
    /// later signs.
    #[test]
    fn a_profile_expires_at_its_expiration_date() {
        let at = |expires: &str| {
            check(
                &ios_profile("ABCDE12345.com.example.notes", expires, ""),
                "ABCDE12345",
                &Declarations::default(),
            )
        };
        assert_eq!(
            at("2026-01-01T00:00:00Z"),
            Err(Refusal::Expired {
                on: "2026-01-01T00:00:00Z".to_owned()
            })
        );
        assert_eq!(at("2026-01-01T00:00:01Z"), Ok(Some(true)));
    }

    /// A macOS profile (`OSX`) signs a Mac bundle claiming the Mac's App ID
    /// and `get-task-allow` keys and the declared domains; it is refused for
    /// an iOS bundle, and an iOS profile for a Mac bundle.
    #[test]
    fn a_macos_profile_signs_a_mac_bundle() {
        let macos = profile_plist(
            ApplePlatform::Macos,
            "ABCDE12345.com.example.notes",
            "2027-01-01T00:00:00Z",
            DOMAINS_ANY,
        );
        assert!(
            macos.contains("<key>com.apple.application-identifier</key>")
                && macos.contains("<key>com.apple.security.get-task-allow</key>"),
            "{macos}"
        );
        let identity = CERTIFICATE_SHA1;
        let at = SystemTime::UNIX_EPOCH + NOW;
        assert_eq!(
            check_on(
                ApplePlatform::Macos,
                &macos,
                "ABCDE12345",
                identity,
                &with_domains(),
                at
            ),
            Ok(Some(true))
        );
        let ios_keys = macos.replace("com.apple.application-identifier", "application-identifier");
        assert_eq!(
            check_on(
                ApplePlatform::Ios,
                &ios_keys,
                "ABCDE12345",
                identity,
                &with_domains(),
                at
            ),
            Err(Refusal::OtherPlatform {
                wanted: "iOS",
                listed: vec!["OSX".to_owned()],
            })
        );
        assert_eq!(
            check_on(
                ApplePlatform::Macos,
                &ios_profile("ABCDE12345.com.example.notes", "2027-01-01T00:00:00Z", "").replace(
                    "<key>application-identifier</key>",
                    "<key>com.apple.application-identifier</key>"
                ),
                "ABCDE12345",
                identity,
                &Declarations::default(),
                at
            ),
            Err(Refusal::OtherPlatform {
                wanted: "OSX",
                listed: vec!["iOS".to_owned(), "xrOS".to_owned()],
            })
        );
    }

    /// A property list missing one of a profile's keys, or holding one of
    /// another shape, is malformed, naming the key, whatever platform the
    /// bundle is for: `Platform` and `TeamIdentifier` each absent, not an
    /// array, empty or with an entry that is no string;
    /// `DeveloperCertificates` absent or with an entry that is not data;
    /// `ExpirationDate` absent or not a date; `Entitlements` absent; and an
    /// App ID without a dot or with an empty prefix.
    #[test]
    fn a_profile_missing_a_key_or_of_another_shape_is_malformed() {
        let profile = ios_profile("ABCDE12345.com.example.notes", "2027-01-01T00:00:00Z", "");
        let platform = "\t<key>Platform</key>\n\t<array>\n\t\t<string>iOS</string>\n\t\t<string>xrOS</string>\n\t</array>\n";
        let team =
            "\t<key>TeamIdentifier</key>\n\t<array>\n\t\t<string>ABCDE12345</string>\n\t</array>\n";
        let certificates = "<data>YSBkZXZlbG9wbWVudCBjZXJ0aWZpY2F0ZQ==</data>";
        let expiry = "<date>2027-01-01T00:00:00Z</date>";
        // Each fragment the cases replace is in the fixture, so no case
        // passes by leaving the profile whole.
        for fragment in [
            platform.to_owned(),
            team.to_owned(),
            format!(
                "\t<key>DeveloperCertificates</key>\n\t<array>\n\t\t{certificates}\n\t</array>\n"
            ),
            format!("\t<key>ExpirationDate</key>\n\t{expiry}\n"),
            "<key>Entitlements</key>".to_owned(),
            "<string>ABCDE12345.com.example.notes</string>".to_owned(),
        ] {
            assert!(profile.contains(&fragment), "{fragment}\n{profile}");
        }
        let cases = [
            ("no Platform", profile.replace(platform, ""), "it has no `Platform` array"),
            (
                "a Platform string",
                profile.replace(platform, "\t<key>Platform</key>\n\t<string>iOS</string>\n"),
                "it has no `Platform` array",
            ),
            (
                "an empty Platform",
                profile.replace(platform, "\t<key>Platform</key>\n\t<array/>\n"),
                "its `Platform` is empty",
            ),
            (
                "a Platform entry that is no string",
                profile.replace(
                    platform,
                    "\t<key>Platform</key>\n\t<array>\n\t\t<string>iOS</string>\n\t\t<integer>1</integer>\n\t</array>\n",
                ),
                "its `Platform` holds an entry that is not a string",
            ),
            (
                "no TeamIdentifier",
                profile.replace(team, ""),
                "it has no `TeamIdentifier` array",
            ),
            (
                "a TeamIdentifier string",
                profile.replace(
                    team,
                    "\t<key>TeamIdentifier</key>\n\t<string>ABCDE12345</string>\n",
                ),
                "it has no `TeamIdentifier` array",
            ),
            (
                "an empty TeamIdentifier",
                profile.replace(team, "\t<key>TeamIdentifier</key>\n\t<array/>\n"),
                "its `TeamIdentifier` is empty",
            ),
            (
                "no DeveloperCertificates",
                profile.replace(
                    &format!("\t<key>DeveloperCertificates</key>\n\t<array>\n\t\t{certificates}\n\t</array>\n"),
                    "",
                ),
                "it has no `DeveloperCertificates` array",
            ),
            (
                "no ExpirationDate",
                profile.replace(&format!("\t<key>ExpirationDate</key>\n\t{expiry}\n"), ""),
                "it has no `ExpirationDate` date",
            ),
            (
                "an ExpirationDate that is no date",
                profile.replace(expiry, "<string>2027-01-01</string>"),
                "it has no `ExpirationDate` date",
            ),
            (
                "no Entitlements",
                profile.replace("<key>Entitlements</key>", "<key>Allowed</key>"),
                "it has no `Entitlements` dictionary",
            ),
            (
                "an App ID with an empty prefix",
                profile.replace(
                    "<string>ABCDE12345.com.example.notes</string>",
                    "<string>.com.example.notes</string>",
                ),
                "its `application-identifier` .com.example.notes is not `<prefix>.<bundle identifier>`",
            ),
            (
                "a TeamIdentifier entry that is no string",
                profile.replace(
                    team,
                    "\t<key>TeamIdentifier</key>\n\t<array>\n\t\t<true/>\n\t</array>\n",
                ),
                "its `TeamIdentifier` holds an entry that is not a string",
            ),
            (
                "a certificate that is no data",
                profile.replace(certificates, "<string>ABCDE</string>"),
                "its `DeveloperCertificates` holds an entry that is not data",
            ),
            (
                "an App ID without a prefix",
                profile.replace(
                    "<string>ABCDE12345.com.example.notes</string>",
                    "<string>ABCDE12345</string>",
                ),
                "its `application-identifier` ABCDE12345 is not `<prefix>.<bundle identifier>`",
            ),
        ];
        let mut failures = Vec::new();
        for (label, bytes, expected) in cases {
            for platform in [ApplePlatform::Ios, ApplePlatform::Macos] {
                let bytes = if platform == ApplePlatform::Macos {
                    bytes.replace(
                        "<key>application-identifier</key>",
                        "<key>com.apple.application-identifier</key>",
                    )
                } else {
                    bytes.clone()
                };
                let expected = if platform == ApplePlatform::Macos {
                    expected.replace(
                        "`application-identifier`",
                        "`com.apple.application-identifier`",
                    )
                } else {
                    expected.to_owned()
                };
                match ProvisioningProfile::try_new(bytes.as_bytes(), platform) {
                    Err(Refusal::Malformed(reason)) if reason == expected => {}
                    found => failures.push(format!("{label} on {platform:?}: {found:?}")),
                }
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// Two defects at once report the first in the order a person fixes
    /// them: another team before an expiry, an expiry before a missing
    /// entitlement.
    #[test]
    fn the_first_defect_in_order_is_reported() {
        let expired = ios_profile("ABCDE12345.com.example.notes", "2025-01-01T00:00:00Z", "");
        assert_eq!(
            check(&expired, "ZZZZZ99999", &with_domains()),
            Err(Refusal::OtherTeam {
                team: team("ZZZZZ99999"),
                listed: vec!["ABCDE12345".to_owned()],
            })
        );
        assert_eq!(
            check(&expired, "ABCDE12345", &with_domains()),
            Err(Refusal::Expired {
                on: "2025-01-01T00:00:00Z".to_owned()
            })
        );
    }

    /// A `false` flag the profile does not list is no claim to allow; a
    /// `true` one is refused as missing.
    #[test]
    fn an_absent_flag_allows_only_false() {
        let without = ios_profile("ABCDE12345.com.example.notes", "2027-01-01T00:00:00Z", "")
            .replace("\t\t<key>get-task-allow</key>\n\t\t<true/>\n", "");
        let profile = ProvisioningProfile::try_new(without.as_bytes(), ApplePlatform::Ios)
            .expect("a profile");
        assert_eq!(profile.get_task_allow(ApplePlatform::Ios), None);
        let claiming = |flag| {
            Entitlements::new(
                ApplePlatform::Ios,
                "ABCDE12345",
                "com.example.notes",
                &team("ABCDE12345"),
                Some(flag),
                &Declarations::default(),
            )
        };
        let identity = CERTIFICATE_SHA1;
        let at = SystemTime::UNIX_EPOCH + NOW;
        let team = team("ABCDE12345");
        assert_eq!(
            profile.check(ApplePlatform::Ios, &team, identity, &claiming(false), at),
            Ok(())
        );
        assert_eq!(
            profile.check(ApplePlatform::Ios, &team, identity, &claiming(true), at),
            Err(Refusal::MissingEntitlement {
                key: "get-task-allow"
            })
        );
    }

    /// What a profile's value allows: a Boolean a flag it does not forbid
    /// and nothing else, a string or the strings of an array as patterns
    /// (an entry of another type allowing nothing), and any other value no
    /// claim but a `false` flag.
    #[test]
    fn a_profile_value_allows_by_its_type() {
        use plist::Value;
        let text = |value: &str| Claim::Text(value.to_owned());
        let list =
            |items: &[&str]| Claim::List(items.iter().map(|item| (*item).to_owned()).collect());
        let array = |items: Vec<Value>| Value::Array(items);
        let cases: Vec<(&str, Value, Claim, Option<&str>)> = vec![
            (
                "granted, true",
                Value::Boolean(true),
                Claim::Flag(true),
                None,
            ),
            (
                "granted, false",
                Value::Boolean(true),
                Claim::Flag(false),
                None,
            ),
            (
                "forbidden, false",
                Value::Boolean(false),
                Claim::Flag(false),
                None,
            ),
            (
                "forbidden, true",
                Value::Boolean(false),
                Claim::Flag(true),
                Some("true"),
            ),
            (
                "a Boolean, text",
                Value::Boolean(true),
                text("a"),
                Some("a"),
            ),
            (
                "a Boolean, a list",
                Value::Boolean(true),
                list(&["a", "b"]),
                Some("a, b"),
            ),
            (
                "a pattern",
                Value::String("applinks:*".to_owned()),
                list(&["applinks:x"]),
                None,
            ),
            (
                "a pattern refusing",
                Value::String("applinks:x".to_owned()),
                list(&["applinks:x", "applinks:y"]),
                Some("applinks:y"),
            ),
            (
                "an array with an entry of another type",
                array(vec![
                    Value::Integer(1.into()),
                    Value::String("a".to_owned()),
                ]),
                text("a"),
                None,
            ),
            (
                "an array of no string",
                array(vec![Value::Integer(1.into())]),
                text("a"),
                Some("a"),
            ),
            (
                "a string, a true flag",
                Value::String("*".to_owned()),
                Claim::Flag(true),
                Some("true"),
            ),
            (
                "an integer, text",
                Value::Integer(1.into()),
                text("a"),
                Some("a"),
            ),
            (
                "an integer, a true flag",
                Value::Integer(1.into()),
                Claim::Flag(true),
                Some("true"),
            ),
            (
                "an integer, a false flag",
                Value::Integer(1.into()),
                Claim::Flag(false),
                None,
            ),
        ];
        let failures: Vec<String> = cases
            .into_iter()
            .filter_map(|(label, allowed, claim, expected)| {
                let found = refused_value(&allowed, &claim);
                (found.as_deref() != expected).then(|| format!("{label}: {found:?}"))
            })
            .collect();
        assert!(failures.is_empty(), "{failures:#?}");
    }
}
