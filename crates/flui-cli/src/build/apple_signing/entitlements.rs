//! The entitlements a signed bundle claims, derived from the profile that
//! allows them and from what the application declares (ADR-0307 §4).
//!
//! Apple's format for the file `codesign --entitlements` reads is a property
//! list in the XML format with LF line endings, no comments and no byte-order
//! mark ("Creating distribution-signed code for the Mac"); the document comes
//! from the writer the bundles' `Info.plist` uses, its keys in byte order.

use serde_json::{Map, Value};

use super::TeamId;
use crate::build::apple_opening::{ApplePlatform, plist_xml_document};
use crate::declarations::Declarations;

/// The entitlement that lists the domains whose links open the application.
pub(crate) const ASSOCIATED_DOMAINS: &str = "com.apple.developer.associated-domains";

/// The entitlement naming the team that signs.
pub(crate) const TEAM_IDENTIFIER: &str = "com.apple.developer.team-identifier";

/// The App ID entitlement of `platform`: `application-identifier` on iOS,
/// `com.apple.application-identifier` on macOS (TN3125).
#[must_use]
pub(crate) fn application_identifier_key(platform: ApplePlatform) -> &'static str {
    match platform {
        ApplePlatform::Ios => "application-identifier",
        ApplePlatform::Macos => "com.apple.application-identifier",
    }
}

/// The entitlement that lets a debugger attach on `platform`.
#[must_use]
pub(crate) fn get_task_allow_key(platform: ApplePlatform) -> &'static str {
    match platform {
        ApplePlatform::Ios => "get-task-allow",
        ApplePlatform::Macos => "com.apple.security.get-task-allow",
    }
}

/// The value of one entitlement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Claim {
    /// A string, such as an App ID.
    Text(String),
    /// A boolean, such as `get-task-allow`.
    Flag(bool),
    /// An array of strings, such as the associated domains.
    List(Vec<String>),
}

/// The entitlements of a bundle signed with a certificate and a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entitlements {
    platform: ApplePlatform,
    /// `<App ID prefix>.<bundle identifier>`.
    application_identifier: String,
    team: TeamId,
    /// The profile's own `get-task-allow`, copied; absent when the profile
    /// states none or was not read.
    get_task_allow: Option<bool>,
    /// `applinks:<domain>` for each associated domain, in the declarations'
    /// order.
    associated_domains: Vec<String>,
}

impl Entitlements {
    /// The entitlements of the bundle `bundle_identifier` for `platform`,
    /// under the App ID prefix `app_id_prefix`, signed by `team`, with the
    /// profile's `get_task_allow` and an `applinks:` entry for each domain
    /// `declarations` associates with the application.
    #[must_use]
    pub(crate) fn new(
        platform: ApplePlatform,
        app_id_prefix: &str,
        bundle_identifier: &str,
        team: &TeamId,
        get_task_allow: Option<bool>,
        declarations: &Declarations,
    ) -> Self {
        Self {
            platform,
            application_identifier: format!("{app_id_prefix}.{bundle_identifier}"),
            team: team.clone(),
            get_task_allow,
            associated_domains: declarations
                .associated_domains()
                .map(|(domain, _)| format!("applinks:{domain}"))
                .collect(),
        }
    }

    /// `<App ID prefix>.<bundle identifier>`.
    #[must_use]
    pub(crate) fn application_identifier(&self) -> &str {
        &self.application_identifier
    }

    /// Every entitlement claimed, in byte order of its key.
    #[must_use]
    pub(crate) fn claims(&self) -> Vec<(&'static str, Claim)> {
        let mut claims = vec![
            (
                application_identifier_key(self.platform),
                Claim::Text(self.application_identifier.clone()),
            ),
            (TEAM_IDENTIFIER, Claim::Text(self.team.as_str().to_owned())),
        ];
        if let Some(allowed) = self.get_task_allow {
            claims.push((get_task_allow_key(self.platform), Claim::Flag(allowed)));
        }
        if !self.associated_domains.is_empty() {
            claims.push((
                ASSOCIATED_DOMAINS,
                Claim::List(self.associated_domains.clone()),
            ));
        }
        claims.sort_by_key(|(key, _)| *key);
        claims
    }

    /// The entitlements as the XML property list `codesign --entitlements`
    /// reads.
    #[must_use]
    pub(crate) fn to_plist(&self) -> String {
        let mut keys = Map::new();
        for (key, claim) in self.claims() {
            let value = match claim {
                Claim::Text(text) => Value::String(text),
                Claim::Flag(flag) => Value::Bool(flag),
                Claim::List(items) => Value::Array(items.into_iter().map(Value::String).collect()),
            };
            keys.insert(key.to_owned(), value);
        }
        plist_xml_document(&keys)
    }
}

#[cfg(test)]
mod tests {
    use super::Entitlements;
    use crate::build::apple_opening::ApplePlatform;
    use crate::build::apple_signing::TeamId;
    use crate::declarations::Declarations;

    fn team() -> TeamId {
        TeamId::try_new("ABCDE12345").expect("a Team ID")
    }

    fn linked() -> Declarations {
        Declarations::of_table(
            "notes",
            "schema = 3\nassociated-domains = [\"notes.example.com\", \"example.com\"]\n",
        )
    }

    /// The iOS entitlements name the App ID under the profile's prefix, the
    /// team, the profile's `get-task-allow` and an `applinks:` entry per
    /// declared domain, as an XML property list with LF endings and no
    /// byte-order mark. The whole document is the golden.
    #[test]
    fn the_ios_entitlements_match_their_golden() {
        let plist = Entitlements::new(
            ApplePlatform::Ios,
            "PREFIX1234",
            "com.example.notes",
            &team(),
            Some(true),
            &linked(),
        )
        .to_plist();
        assert_eq!(
            plist,
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
             \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \x20   <key>application-identifier</key>\n\
             \x20   <string>PREFIX1234.com.example.notes</string>\n\
             \x20   <key>com.apple.developer.associated-domains</key>\n\
             \x20   <array>\n\
             \x20       <string>applinks:example.com</string>\n\
             \x20       <string>applinks:notes.example.com</string>\n\
             \x20   </array>\n\
             \x20   <key>com.apple.developer.team-identifier</key>\n\
             \x20   <string>ABCDE12345</string>\n\
             \x20   <key>get-task-allow</key>\n\
             \x20   <true/>\n\
             </dict>\n\
             </plist>\n"
        );
        assert!(!plist.contains('\r') && !plist.starts_with('\u{feff}'));
    }

    /// The macOS entitlements take macOS's key names, and an application
    /// that declares no domain and a profile that states no
    /// `get-task-allow` claim neither.
    #[test]
    fn the_macos_entitlements_take_the_macos_keys() {
        let plist = Entitlements::new(
            ApplePlatform::Macos,
            "ABCDE12345",
            "com.example.notes",
            &team(),
            Some(false),
            &Declarations::default(),
        )
        .to_plist();
        for expected in [
            "<key>com.apple.application-identifier</key>\n    <string>ABCDE12345.com.example.notes</string>",
            "<key>com.apple.security.get-task-allow</key>\n    <false/>",
            "<key>com.apple.developer.team-identifier</key>",
        ] {
            assert!(plist.contains(expected), "{expected}\n{plist}");
        }
        assert!(!plist.contains("associated-domains"), "{plist}");
        let without = Entitlements::new(
            ApplePlatform::Macos,
            "ABCDE12345",
            "com.example.notes",
            &team(),
            None,
            &Declarations::default(),
        )
        .to_plist();
        assert!(!without.contains("get-task-allow"), "{without}");
    }
}
