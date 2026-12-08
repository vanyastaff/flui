//! A provisioning profile, read from the property list `security cms -D`
//! decodes from it, and the checks that it allows what a bundle claims.
//!
//! The keys read are those TN3125 ("Inside Code Signing: Provisioning
//! Profiles") names: `Platform`, `TeamIdentifier`, `ExpirationDate` and the
//! `Entitlements` allowlist, in which a value may be `*` or end in `*` (a
//! wildcard App ID, `ABCDE12345.*`). "Every entitlement claimed by the app
//! must be in the profile's allowlist but the reverse isn't true", so each
//! claim is checked here before `codesign` runs, and a missing capability is
//! named instead of surfacing later as a bundle the device refuses.

use std::fmt;
use std::time::SystemTime;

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
    /// The App ID the profile's entitlements name, possibly a wildcard.
    application_identifier: String,
    /// `ExpirationDate`.
    expires: plist::Date,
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
    /// profile's keys.
    pub(crate) fn try_new(bytes: &[u8], platform: ApplePlatform) -> Result<Self, Refusal> {
        let value = plist::Value::from_reader(std::io::Cursor::new(bytes))
            .map_err(|error| Refusal::Malformed(error.to_string()))?;
        let top = value
            .into_dictionary()
            .ok_or_else(|| Refusal::Malformed("its top level is not a dictionary".to_owned()))?;
        let strings = |key: &str| -> Vec<String> {
            top.get(key)
                .and_then(plist::Value::as_array)
                .map_or_else(Vec::new, |items| {
                    items
                        .iter()
                        .filter_map(plist::Value::as_string)
                        .map(str::to_owned)
                        .collect::<Vec<String>>()
                })
        };
        let platforms = strings("Platform");
        let teams = strings("TeamIdentifier");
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
        Ok(Self {
            platforms,
            teams,
            application_identifier,
            expires,
            entitlements,
        })
    }

    /// The App ID prefix the profile's App ID is under: the part before its
    /// first dot, which a bundle's App ID entitlement takes.
    #[must_use]
    pub(crate) fn app_id_prefix(&self) -> &str {
        self.application_identifier
            .split_once('.')
            .map_or(self.application_identifier.as_str(), |(prefix, _)| prefix)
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

    /// Whether this profile lets a bundle of `platform` signed by `team`
    /// claim `entitlements`, at `now`.
    ///
    /// # Errors
    ///
    /// The first [`Refusal`], in the order a person fixes them: the
    /// platform, the team, the App ID, the expiry, then each entitlement.
    pub(crate) fn check(
        &self,
        platform: ApplePlatform,
        team: &TeamId,
        entitlements: &Entitlements,
        now: SystemTime,
    ) -> Result<(), Refusal> {
        let wanted = match platform {
            ApplePlatform::Ios => "iOS",
            ApplePlatform::Macos => "OSX",
        };
        if !self.platforms.is_empty() && !self.platforms.iter().any(|listed| listed == wanted) {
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

/// The first value of `claim` the profile's `allowed` does not allow,
/// `None` when it allows all of them.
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

    use super::{ProvisioningProfile, Refusal};
    use crate::build::apple_opening::ApplePlatform;
    use crate::build::apple_signing::TeamId;
    use crate::build::apple_signing::entitlements::Entitlements;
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
        let profile = ProvisioningProfile::try_new(profile.as_bytes(), ApplePlatform::Ios)?;
        let get_task_allow = profile.get_task_allow(ApplePlatform::Ios);
        let entitlements = Entitlements::new(
            ApplePlatform::Ios,
            profile.app_id_prefix(),
            "com.example.notes",
            &team(signer),
            get_task_allow,
            declarations,
        );
        profile
            .check(
                ApplePlatform::Ios,
                &team(signer),
                &entitlements,
                SystemTime::UNIX_EPOCH + NOW,
            )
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
                "no `ExpirationDate` date",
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
}
