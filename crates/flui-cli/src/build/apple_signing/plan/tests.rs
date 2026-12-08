use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{BundlePlatform, Mode, Plan, Request};
use crate::build::apple_opening::ApplePlatform;
use crate::build::apple_signing::testing::{ASSOCIATED_DOMAINS_ANY, profile_plist};
use crate::build::apple_signing::{BundleSigning, Error, Settings, SigningIdentity, TeamId};
use crate::declarations::Declarations;

/// 2026-01-01T00:00:00Z.
const NOW: Duration = Duration::from_hours(490_896);
const CERTIFICATE: &str = "Apple Development: Jane Doe (ABCDE12345)";

/// One row of the resolution table: its label, the host, the bundle, the
/// table, the declarations, the mode, and how it is signed or refused.
type Case<'a> = (
    &'a str,
    Host,
    BundlePlatform,
    Settings,
    &'a Declarations,
    Mode,
    Result<BundleSigning, Error>,
);

fn settings(identity: Option<&str>, team: Option<&str>, ios: bool, macos: bool) -> Settings {
    Settings {
        identity: identity.map(|identity| SigningIdentity::try_new(identity).expect("identity")),
        team: team.map(|team| TeamId::try_new(team).expect("team")),
        ios_profile: ios.then(|| PathBuf::from("signing/notes.mobileprovision")),
        macos_profile: macos.then(|| PathBuf::from("signing/notes.provisionprofile")),
    }
}

fn domains() -> Declarations {
    Declarations::of_table(
        "notes",
        "schema = 3\nassociated-domains = [\"notes.example.com\"]\n",
    )
}

/// The host a plan is resolved on: whether it signs, whether the profile
/// files exist and how large they are, and what `security cms -D` prints.
struct Host {
    signs: bool,
    profile_bytes: Option<u64>,
    decoded: Result<String, String>,
}

impl Host {
    fn mac(decoded: String) -> Self {
        Self {
            signs: true,
            profile_bytes: Some(12_000),
            decoded: Ok(decoded),
        }
    }

    fn linux() -> Self {
        Self {
            signs: false,
            profile_bytes: Some(12_000),
            decoded: Err("BUG: no `security` off macOS".to_owned()),
        }
    }

    fn resolve(
        &self,
        platform: BundlePlatform,
        settings: &Settings,
        declarations: &Declarations,
        mode: Mode,
    ) -> Result<Plan, Error> {
        Plan::resolve(&Request {
            platform,
            settings: Some(settings),
            project_dir: Path::new("/project"),
            bundle_identifier: "com.example.notes",
            declarations,
            mode,
            host_signs: self.signs,
            decode: &|path| {
                assert!(self.signs, "decoded off macOS: {}", path.display());
                self.decoded.clone().map(String::into_bytes)
            },
            profile_bytes: &|_| self.profile_bytes,
            now: SystemTime::UNIX_EPOCH + NOW,
        })
    }
}

fn ios_profile(entitlements: &str) -> String {
    profile_plist(
        ApplePlatform::Ios,
        "ABCDE12345.com.example.notes",
        "2027-01-01T00:00:00Z",
        entitlements,
    )
}

/// Each signing `flui.toml` and the host ask for is either planned or
/// refused before the build compiles, with the refusal naming what to
/// change; a Simulator bundle is always ad hoc, and a build naming no
/// identity is unsigned.
#[test]
fn every_refusal_is_made_before_the_compile() {
    let none = Declarations::default();
    let with_domains = domains();
    let signed = ios_profile(ASSOCIATED_DOMAINS_ANY);
    let device = BundlePlatform::Ios;
    let full = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, true);
    let profile = PathBuf::from("/project/signing/notes.mobileprovision");
    let cases: Vec<Case<'_>> = vec![
        (
            "no signing",
            Host::linux(),
            device,
            Settings::default(),
            &none,
            Mode::Build,
            Ok(BundleSigning::Unsigned),
        ),
        (
            "the Simulator",
            Host::linux(),
            BundlePlatform::IosSimulator,
            full.clone(),
            &with_domains,
            Mode::Build,
            Ok(BundleSigning::AdHoc),
        ),
        (
            "a profile without an identity",
            Host::linux(),
            device,
            settings(None, Some("ABCDE12345"), true, false),
            &none,
            Mode::Build,
            Err(Error::ProfileWithoutIdentity { key: "ios_profile" }),
        ),
        (
            "an ad hoc device",
            Host::linux(),
            device,
            settings(Some("-"), None, false, false),
            &none,
            Mode::Build,
            Err(Error::AdHocDevice),
        ),
        (
            "a device without a profile",
            Host::linux(),
            device,
            settings(Some(CERTIFICATE), Some("ABCDE12345"), false, false),
            &none,
            Mode::Build,
            Err(Error::DeviceNeedsProfile),
        ),
        (
            "a profile without a team",
            Host::linux(),
            device,
            settings(Some(CERTIFICATE), None, true, false),
            &none,
            Mode::Build,
            Err(Error::ProfileWithoutTeam { key: "ios_profile" }),
        ),
        (
            "a missing profile",
            Host {
                profile_bytes: None,
                ..Host::linux()
            },
            device,
            full.clone(),
            &none,
            Mode::Build,
            Err(Error::ProfileMissing {
                key: "ios_profile",
                path: profile.clone(),
            }),
        ),
        (
            "an oversized profile",
            Host {
                profile_bytes: Some(2 << 20),
                ..Host::linux()
            },
            device,
            full.clone(),
            &none,
            Mode::Build,
            Err(Error::ProfileTooLarge {
                path: profile.clone(),
                bytes: 2 << 20,
                limit: 1 << 20,
            }),
        ),
        (
            "a certificate off macOS",
            Host::linux(),
            device,
            full.clone(),
            &none,
            Mode::Build,
            Err(Error::NeedsMacos),
        ),
        (
            "a dry run off macOS",
            Host::linux(),
            device,
            full.clone(),
            &with_domains,
            Mode::DryRun,
            Ok(BundleSigning::Signed),
        ),
        (
            "an undecodable profile",
            Host {
                decoded: Err("security: unable to decode".to_owned()),
                ..Host::mac(String::new())
            },
            device,
            full.clone(),
            &none,
            Mode::Build,
            Err(Error::Undecodable {
                path: profile.clone(),
                reason: "security: unable to decode".to_owned(),
            }),
        ),
        (
            "a profile without Associated Domains",
            Host::mac(ios_profile("")),
            device,
            full.clone(),
            &with_domains,
            Mode::Build,
            Err(Error::Profile {
                path: profile,
                refusal: super::super::profile::Refusal::MissingEntitlement {
                    key: "com.apple.developer.associated-domains",
                },
            }),
        ),
        (
            "a device on macOS",
            Host::mac(signed.clone()),
            device,
            full.clone(),
            &with_domains,
            Mode::Build,
            Ok(BundleSigning::Signed),
        ),
        (
            "a Mac with domains and no profile",
            Host::mac(signed.clone()),
            BundlePlatform::Macos,
            settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false),
            &with_domains,
            Mode::Build,
            Err(Error::DomainsNeedProfile {
                domains: "notes.example.com".to_owned(),
            }),
        ),
        (
            "a Mac without domains or a profile",
            Host::mac(signed.clone()),
            BundlePlatform::Macos,
            settings(Some(CERTIFICATE), None, false, false),
            &none,
            Mode::Build,
            Ok(BundleSigning::Signed),
        ),
        (
            "a Mac certificate off macOS",
            Host::linux(),
            BundlePlatform::Macos,
            settings(Some(CERTIFICATE), None, false, false),
            &none,
            Mode::Build,
            Err(Error::NeedsMacos),
        ),
        (
            "an ad hoc Mac with a profile",
            Host::linux(),
            BundlePlatform::Macos,
            settings(Some("-"), None, false, true),
            &none,
            Mode::Build,
            Err(Error::AdHocWithProfile {
                key: "macos_profile",
            }),
        ),
        (
            "an ad hoc Mac",
            Host::mac(signed.clone()),
            BundlePlatform::Macos,
            settings(Some("-"), None, false, false),
            &none,
            Mode::Build,
            Ok(BundleSigning::AdHoc),
        ),
        (
            "an ad hoc Mac off macOS",
            Host::linux(),
            BundlePlatform::Macos,
            settings(Some("-"), None, false, false),
            &none,
            Mode::Build,
            Err(Error::NeedsMacos),
        ),
        (
            "a Mac profile for iOS",
            Host::mac(signed),
            BundlePlatform::Macos,
            full,
            &none,
            Mode::Build,
            Err(Error::Profile {
                path: PathBuf::from("/project/signing/notes.provisionprofile"),
                refusal: super::super::profile::Refusal::Malformed(
                    "its entitlements name no `com.apple.application-identifier`".to_owned(),
                ),
            }),
        ),
    ];
    let mut failures = Vec::new();
    for (label, host, platform, settings, declarations, mode, expected) in cases {
        let found = host
            .resolve(platform, &settings, declarations, mode)
            .map(|plan| plan.signing());
        if found != expected {
            failures.push(format!("{label}: {found:?}"));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// A dry run lists the profile's decoding before the compile, then the
/// profile's copy, `codesign` with the entitlements and the verification,
/// with the entitlements plist the bundle claims; off macOS it says the
/// profile was not read.
#[test]
fn a_dry_run_lists_the_entitlements_and_every_command() {
    let full = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false);
    let plan = Host::mac(ios_profile(ASSOCIATED_DOMAINS_ANY))
        .resolve(BundlePlatform::Ios, &full, &domains(), Mode::DryRun)
        .expect("a plan");
    let description = plan.describe(Path::new("out/Notes.app"), "com.example.notes", &domains());
    assert_eq!(
        description.before_compile,
        vec!["security cms -D -i /project/signing/notes.mobileprovision"]
    );
    assert_eq!(
        description.after_staging,
        vec![
            "cp /project/signing/notes.mobileprovision out/Notes.app/embedded.mobileprovision",
            "codesign --force --sign 'Apple Development: Jane Doe (ABCDE12345)' --entitlements \
             Notes.entitlements out/Notes.app",
            "codesign --verify --strict --verbose=2 out/Notes.app",
        ]
    );
    assert_eq!(
        description.entitlements_file.as_deref(),
        Some("Notes.entitlements")
    );
    let plist = description.entitlements.clone().expect("entitlements");
    for claimed in [
        "<string>ABCDE12345.com.example.notes</string>",
        "<string>applinks:notes.example.com</string>",
        "<key>get-task-allow</key>\n    <true/>",
    ] {
        assert!(plist.contains(claimed), "{claimed}\n{plist}");
    }
    let text = description.to_text();
    assert!(text.contains("Notes.entitlements:\n<?xml"), "{text}");
    assert!(description.notes.is_empty(), "{:?}", description.notes);

    let off_macos = Host::linux()
        .resolve(BundlePlatform::Ios, &full, &domains(), Mode::DryRun)
        .expect("a plan")
        .describe(Path::new("out/Notes.app"), "com.example.notes", &domains());
    assert!(
        off_macos
            .notes
            .iter()
            .any(|note| note.contains("decoded and checked only on macOS")),
        "{:?}",
        off_macos.notes
    );
    assert!(
        !off_macos
            .entitlements
            .expect("entitlements")
            .contains("get-task-allow"),
        "the profile's get-task-allow is unknown off macOS"
    );

    let simulator = Plan::unconfigured(BundlePlatform::IosSimulator).describe(
        Path::new("out/Notes.app"),
        "com.example.notes",
        &domains(),
    );
    assert_eq!(simulator.signing, BundleSigning::AdHoc);
    assert_eq!(simulator.entitlements, None);
    assert_eq!(
        simulator.after_staging,
        vec![
            "codesign --force --sign - out/Notes.app",
            "codesign --verify --strict --verbose=2 out/Notes.app",
        ]
    );
    let unsigned = Plan::unconfigured(BundlePlatform::Ios);
    assert!(
        unsigned.remark(&domains()).is_some_and(
            |remark| remark.contains("not signed") && remark.contains("notes.example.com")
        ),
        "{:?}",
        unsigned.remark(&domains())
    );
}

/// Signing a staged bundle copies the profile in, writes the entitlements,
/// signs the nested framework before the bundle and verifies last; the
/// profile is checked again against what the bundle claims then, and an
/// unsigned plan runs nothing.
#[test]
fn signing_copies_the_profile_and_signs_inside_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("signing")).expect("signing dir");
    let profile_bytes = b"a CMS envelope".as_slice();
    std::fs::write(project.join("signing/notes.mobileprovision"), profile_bytes).expect("profile");
    let bundle = dir.path().join("Notes.app");
    std::fs::create_dir_all(bundle.join("Frameworks/Core.framework")).expect("framework");
    let scratch = dir.path().join("scratch");
    std::fs::create_dir(&scratch).expect("scratch");
    let full = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false);
    let decoded = ios_profile("");
    let plan = Plan::resolve(&Request {
        platform: BundlePlatform::Ios,
        settings: Some(&full),
        project_dir: &project,
        bundle_identifier: "com.example.notes",
        declarations: &Declarations::default(),
        mode: Mode::Build,
        host_signs: true,
        decode: &|_| Ok(decoded.clone().into_bytes()),
        profile_bytes: &|_| Some(14),
        now: SystemTime::UNIX_EPOCH + NOW,
    })
    .expect("a plan");

    let mut ran: Vec<String> = Vec::new();
    plan.sign(
        &bundle,
        "com.example.notes",
        &Declarations::default(),
        &scratch,
        &mut |program: &str, args: &[OsString]| {
            ran.push(super::shell_line(program, args));
            Ok(Vec::new())
        },
    )
    .expect("signed");
    let entitlements = scratch.join("Notes.entitlements");
    assert_eq!(
        ran,
        vec![
            super::shell_line(
                "codesign",
                &super::sign_args(
                    &SigningIdentity::try_new(CERTIFICATE).expect("identity"),
                    ApplePlatform::Ios,
                    &bundle.join("Frameworks/Core.framework"),
                    None,
                    false,
                ),
            ),
            super::shell_line(
                "codesign",
                &super::sign_args(
                    &SigningIdentity::try_new(CERTIFICATE).expect("identity"),
                    ApplePlatform::Ios,
                    &bundle,
                    Some(&entitlements),
                    true,
                ),
            ),
            super::shell_line("codesign", &super::verify_args(&bundle)),
        ]
    );
    assert_eq!(
        std::fs::read(bundle.join("embedded.mobileprovision")).expect("embedded profile"),
        profile_bytes
    );
    let written = std::fs::read_to_string(&entitlements).expect("entitlements written");
    assert!(
        written.contains("ABCDE12345.com.example.notes"),
        "{written}"
    );

    // The bundle that was staged declares a domain the profile does not allow.
    let refused = plan.sign(
        &bundle,
        "com.example.notes",
        &domains(),
        &scratch,
        &mut |_, _| panic!("no tool runs once the profile refuses"),
    );
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.to_string().contains("Associated Domains capability")),
        "{refused:?}"
    );

    Plan::unconfigured(BundlePlatform::Ios)
        .sign(
            &bundle,
            "com.example.notes",
            &domains(),
            &scratch,
            &mut |_, _| panic!("an unsigned bundle runs no tool"),
        )
        .expect("nothing to sign");
}
