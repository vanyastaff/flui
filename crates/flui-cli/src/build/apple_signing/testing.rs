//! Provisioning profiles for the tests of the signing, as `security cms -D`
//! prints them.

use crate::build::apple_opening::ApplePlatform;

use super::entitlements::{application_identifier_key, get_task_allow_key};

/// The decoded property list of a development profile of team
/// `ABCDE12345` for `platform`, its App ID `app_id`, expiring at `expires`
/// (`2027-01-01T00:00:00Z`), listing one certificate (`CERTIFICATE_SHA1`),
/// with `entitlements` (property-list entries)
/// added to its allowlist.
pub(super) fn profile_plist(
    platform: ApplePlatform,
    app_id: &str,
    expires: &str,
    entitlements: &str,
) -> String {
    let platforms = match platform {
        ApplePlatform::Ios => "\t\t<string>iOS</string>\n\t\t<string>xrOS</string>\n",
        ApplePlatform::Macos => "\t\t<string>OSX</string>\n",
    };
    let app_id_key = application_identifier_key(platform);
    let get_task_allow_key = get_task_allow_key(platform);
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \
         \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n\
         \t<key>AppIDName</key>\n\t<string>Notes</string>\n\
         \t<key>ApplicationIdentifierPrefix</key>\n\t<array>\n\t\t<string>ABCDE12345</string>\n\t</array>\n\
         \t<key>DeveloperCertificates</key>\n\t<array>\n\t\t<data>{CERTIFICATE_BASE64}</data>\n\t</array>\n\
         \t<key>Entitlements</key>\n\t<dict>\n\
         \t\t<key>{app_id_key}</key>\n\t\t<string>{app_id}</string>\n\
         \t\t<key>com.apple.developer.team-identifier</key>\n\t\t<string>ABCDE12345</string>\n\
         \t\t<key>{get_task_allow_key}</key>\n\t\t<true/>\n\
         \t\t<key>keychain-access-groups</key>\n\t\t<array>\n\t\t\t<string>ABCDE12345.*</string>\n\t\t</array>\n\
         {entitlements}\
         \t</dict>\n\
         \t<key>ExpirationDate</key>\n\t<date>{expires}</date>\n\
         \t<key>Name</key>\n\t<string>Notes Development</string>\n\
         \t<key>Platform</key>\n\t<array>\n{platforms}\t</array>\n\
         \t<key>TeamIdentifier</key>\n\t<array>\n\t\t<string>ABCDE12345</string>\n\t</array>\n\
         </dict>\n</plist>\n"
    )
}

/// The allowlist entry of a profile whose App ID has the Associated Domains
/// capability.
pub(super) const ASSOCIATED_DOMAINS_ANY: &str =
    "\t\t<key>com.apple.developer.associated-domains</key>\n\t\t<string>*</string>\n";

/// The DER bytes of the one certificate `profile_plist` lists, as
/// `<data>` holds them in base64.
const CERTIFICATE_BASE64: &str = "YSBkZXZlbG9wbWVudCBjZXJ0aWZpY2F0ZQ==";

/// The SHA-1 hash of that certificate, as `[signing.apple] identity` names
/// it: the hash of the bytes `a development certificate`.
pub(super) const CERTIFICATE_SHA1: &str = "271C1575C7DD12D689179D3028AA4FAA5525957D";

/// The plan of a Mac bundle signed as `[signing.apple] identity` alone says.
pub(super) fn mac_plan(identity: Option<&str>) -> super::Plan {
    let settings = super::Settings {
        identity: identity.map(|name| super::Identity::try_new(name).expect("an identity")),
        ..super::Settings::default()
    };
    super::Plan::resolve(&super::plan::Request {
        platform: super::BundlePlatform::Macos,
        settings: Some(&settings),
        project_dir: std::path::Path::new("/project"),
        bundle_identifier: "com.example.notes",
        declarations: &crate::declarations::Declarations::default(),
        mode: super::Mode::Build,
        host_signs: true,
        read_profile: &|_| unreachable!("BUG: no profile is named"),
        decode: &|_| unreachable!("BUG: no profile is named"),
        list_identities: &|| unreachable!("BUG: no profile is named"),
        clock: super::plan::Clock::System,
    })
    .expect("a plan")
}
