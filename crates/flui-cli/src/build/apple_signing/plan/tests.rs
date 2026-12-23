use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{
    BundlePlatform, Clock, MAX_PROFILE_BYTES, Mode, Plan, ProfileFile, Request, prefixed_platform,
    read_profile,
};
use crate::build::apple_opening::ApplePlatform;
use crate::build::apple_signing::codesign::{CodeItem, shell_line, sign_args, verify_args};
use crate::build::apple_signing::profile::Refusal;
use crate::build::apple_signing::testing::{
    ASSOCIATED_DOMAINS_ANY, CERTIFICATE_SHA1, profile_plist,
};
use crate::build::apple_signing::{Error, Identity, Settings, Signature, TeamId};
use crate::declarations::Declarations;

/// 2026-01-01T00:00:00Z.
const NOW: Duration = Duration::from_hours(490_896);
const CERTIFICATE: &str = "Apple Development: Jane Doe (ABCDE12345)";
/// A certificate issued to the team, whose parentheses hold its Team ID.
const DISTRIBUTION: &str = "Apple Distribution: Acme Inc (ABCDE12345)";

/// The bytes the tests' profile file holds; `security cms -D` is a
/// stand-in that returns the host's decoded plist for them.
const ENVELOPE: &[u8] = b"a CMS envelope";

/// One row of the resolution table: its label, the host, the bundle, the
/// table, the declarations, the mode, and how it is signed or refused.
type Case<'a> = (
    &'a str,
    Host,
    BundlePlatform,
    Settings,
    &'a Declarations,
    Mode,
    Result<Signature, Error>,
);

fn settings(identity: Option<&str>, team: Option<&str>, ios: bool, macos: bool) -> Settings {
    Settings {
        identity: identity.map(|identity| Identity::try_new(identity).expect("identity")),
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

/// The host a plan is resolved on: whether it signs, what reading the
/// profile file gives, what `security cms -D` prints, and what `security
/// find-identity -v -p codesigning` lists.
struct Host {
    signs: bool,
    profile: std::io::Result<ProfileFile>,
    decoded: Result<String, String>,
    identities: Result<String, String>,
}

/// The keychain of the tests' Mac: the certificate the profile lists, by
/// [`CERTIFICATE`], and a distribution certificate it does not list.
fn keychain() -> String {
    format!(
        "  1) {CERTIFICATE_SHA1} \"{CERTIFICATE}\"\n  2) {OTHER_SHA1} \"Apple Distribution: \
         Acme Inc (ABCDE12345)\"\n     2 valid identities found\n"
    )
}

/// The hash of a certificate the tests' profile does not list.
const OTHER_SHA1: &str = "0123456789ABCDEF0123456789ABCDEF01234567";

impl Host {
    fn mac(decoded: String) -> Self {
        Self {
            signs: true,
            profile: Ok(ProfileFile::Read(ENVELOPE.to_vec())),
            decoded: Ok(decoded),
            identities: Ok(keychain()),
        }
    }

    fn linux() -> Self {
        Self {
            signs: false,
            profile: Ok(ProfileFile::Read(ENVELOPE.to_vec())),
            decoded: Err("BUG: no `security` off macOS".to_owned()),
            identities: Err("BUG: no `security` off macOS".to_owned()),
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
            read_profile: &|_| match &self.profile {
                Ok(bytes) => Ok(bytes.clone()),
                Err(error) => Err(std::io::Error::new(error.kind(), error.to_string())),
            },
            decode: &|bytes| {
                assert!(self.signs, "decoded off macOS");
                assert_eq!(bytes, ENVELOPE, "the bytes read are the bytes decoded");
                self.decoded.clone().map(String::into_bytes)
            },
            list_identities: &|| {
                assert!(self.signs, "the keychain listed off macOS");
                self.identities.clone().map(String::into_bytes)
            },
            clock: Clock::Fixed(SystemTime::UNIX_EPOCH + NOW),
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

fn macos_profile(entitlements: &str) -> String {
    profile_plist(
        ApplePlatform::Macos,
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
    let mac = BundlePlatform::Macos;
    let full = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, true);
    let profile = PathBuf::from("/project/signing/notes.mobileprovision");
    let mac_profile = PathBuf::from("/project/signing/notes.provisionprofile");
    let bytes = |length: u64| {
        Ok(ProfileFile::Read(vec![
            0;
            usize::try_from(length)
                .expect("a length")
        ]))
    };
    let cases: Vec<Case<'_>> = vec![
        (
            "no signing",
            Host::linux(),
            device,
            Settings::default(),
            &none,
            Mode::Build,
            Ok(Signature::Unsigned),
        ),
        (
            "the Simulator",
            Host::linux(),
            BundlePlatform::IosSimulator,
            full.clone(),
            &with_domains,
            Mode::Build,
            Ok(Signature::AdHoc),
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
            "a Mac profile without an identity",
            Host::linux(),
            mac,
            settings(None, Some("ABCDE12345"), false, true),
            &none,
            Mode::Build,
            Err(Error::ProfileWithoutIdentity {
                key: "macos_profile",
            }),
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
            "a distribution certificate of another team",
            Host::mac(signed.clone()),
            mac,
            settings(Some(DISTRIBUTION), Some("ZZZZZ99999"), false, false),
            &none,
            Mode::DryRun,
            Err(Error::IdentityOfOtherTeam {
                named: "ABCDE12345".to_owned(),
                team: TeamId::try_new("ZZZZZ99999").expect("team"),
            }),
        ),
        (
            "a development certificate whose parentheses are not the team",
            Host::mac(signed.clone()),
            mac,
            settings(Some(CERTIFICATE), Some("ZZZZZ99999"), false, false),
            &none,
            Mode::DryRun,
            Ok(Signature::Signed),
        ),
        (
            "a common name whose certificate the profile does not list",
            Host::mac(ios_profile("")),
            device,
            settings(Some(DISTRIBUTION), Some("ABCDE12345"), true, false),
            &none,
            Mode::DryRun,
            Err(Error::Profile {
                path: profile.clone(),
                refusal: Refusal::CertificateNotListed {
                    sha1: OTHER_SHA1.to_owned(),
                    listed: vec![CERTIFICATE_SHA1.to_owned()],
                },
            }),
        ),
        (
            "a common name the keychain does not hold",
            Host::mac(ios_profile("")),
            device,
            settings(
                Some("Mac Developer: Nobody"),
                Some("ABCDE12345"),
                true,
                false,
            ),
            &none,
            Mode::Build,
            Err(Error::IdentityNotInKeychain {
                name: "Mac Developer: Nobody".to_owned(),
            }),
        ),
        (
            "a common name several certificates contain",
            Host::mac(ios_profile("")),
            device,
            settings(Some("Apple"), Some("ABCDE12345"), true, false),
            &none,
            Mode::Build,
            Err(Error::IdentityAmbiguous {
                name: "Apple".to_owned(),
                matches: format!(
                    "Apple Distribution: Acme Inc (ABCDE12345) ({OTHER_SHA1}), {CERTIFICATE} \
                     ({CERTIFICATE_SHA1})"
                ),
            }),
        ),
        (
            "a keychain that cannot be listed",
            Host {
                identities: Err("security: no keychain".to_owned()),
                ..Host::mac(ios_profile(""))
            },
            device,
            full.clone(),
            &none,
            Mode::Build,
            Err(Error::KeychainUnlisted {
                reason: "security: no keychain".to_owned(),
            }),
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
                profile: Ok(ProfileFile::Missing),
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
            "a missing Mac profile",
            Host {
                profile: Ok(ProfileFile::Missing),
                ..Host::mac(String::new())
            },
            mac,
            full.clone(),
            &none,
            Mode::Build,
            Err(Error::ProfileMissing {
                key: "macos_profile",
                path: mac_profile.clone(),
            }),
        ),
        (
            "a profile that is not a file",
            Host {
                profile: Ok(ProfileFile::NotAFile),
                ..Host::linux()
            },
            device,
            full.clone(),
            &none,
            Mode::DryRun,
            Err(Error::ProfileNotAFile {
                key: "ios_profile",
                path: profile.clone(),
            }),
        ),
        (
            "an unreadable profile",
            Host {
                profile: Err(std::io::Error::other("permission denied")),
                ..Host::linux()
            },
            device,
            full.clone(),
            &none,
            Mode::Build,
            Err(Error::ProfileUnreadable {
                path: profile.clone(),
                reason: "permission denied".to_owned(),
            }),
        ),
        (
            "a profile one byte over the bound",
            Host {
                profile: bytes(MAX_PROFILE_BYTES + 1),
                ..Host::linux()
            },
            device,
            full.clone(),
            &none,
            Mode::DryRun,
            Err(Error::ProfileTooLarge {
                path: profile.clone(),
                limit: 1 << 20,
            }),
        ),
        (
            "a profile at the bound",
            Host {
                profile: bytes(MAX_PROFILE_BYTES),
                ..Host::linux()
            },
            device,
            full.clone(),
            &none,
            Mode::DryRun,
            Ok(Signature::Signed),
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
            Ok(Signature::Signed),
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
                path: profile.clone(),
                refusal: Refusal::MissingEntitlement {
                    key: "com.apple.developer.associated-domains",
                },
            }),
        ),
        (
            "a profile without the certificate",
            Host::mac(ios_profile("")),
            device,
            settings(
                Some("0123456789ABCDEF0123456789ABCDEF01234567"),
                Some("ABCDE12345"),
                true,
                false,
            ),
            &none,
            Mode::Build,
            Err(Error::Profile {
                path: profile,
                refusal: Refusal::CertificateNotListed {
                    sha1: "0123456789ABCDEF0123456789ABCDEF01234567".to_owned(),
                    listed: vec![CERTIFICATE_SHA1.to_owned()],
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
            Ok(Signature::Signed),
        ),
        (
            "a Mac with its profile on macOS",
            Host::mac(macos_profile(ASSOCIATED_DOMAINS_ANY)),
            mac,
            settings(Some(CERTIFICATE_SHA1), Some("ABCDE12345"), false, true),
            &with_domains,
            Mode::Build,
            Ok(Signature::Signed),
        ),
        (
            "a Mac with domains and no profile",
            Host::mac(signed.clone()),
            mac,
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
            mac,
            settings(Some(CERTIFICATE), None, false, false),
            &none,
            Mode::Build,
            Ok(Signature::Signed),
        ),
        (
            "a Mac certificate off macOS",
            Host::linux(),
            mac,
            settings(Some(CERTIFICATE), None, false, false),
            &none,
            Mode::Build,
            Err(Error::NeedsMacos),
        ),
        (
            "an ad hoc Mac with a profile",
            Host::linux(),
            mac,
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
            mac,
            settings(Some("-"), None, false, false),
            &none,
            Mode::Build,
            Ok(Signature::AdHoc),
        ),
        (
            "an ad hoc Mac off macOS",
            Host::linux(),
            mac,
            settings(Some("-"), None, false, false),
            &none,
            Mode::Build,
            Err(Error::NeedsMacos),
        ),
        (
            "an iOS profile for a Mac",
            Host::mac(signed),
            mac,
            full,
            &none,
            Mode::Build,
            Err(Error::Profile {
                path: mac_profile,
                refusal: Refusal::Malformed(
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

/// The profile file is read to one byte past the bound and no further; a
/// path with nothing there is missing, and a directory or a FIFO is not a
/// file, found without opening and waiting on the FIFO.
#[test]
fn a_profile_is_read_to_one_byte_past_its_bound() {
    let dir = tempfile::tempdir().expect("temp dir");
    let large = dir.path().join("large.mobileprovision");
    let limit = usize::try_from(MAX_PROFILE_BYTES).expect("a length");
    std::fs::write(&large, vec![7; limit + 10]).expect("a large profile");
    assert!(
        matches!(read_profile(&large).expect("read"), ProfileFile::Read(bytes) if bytes.len() == limit + 1)
    );
    let small = dir.path().join("small.mobileprovision");
    std::fs::write(&small, ENVELOPE).expect("a profile");
    assert_eq!(
        read_profile(&small).expect("read"),
        ProfileFile::Read(ENVELOPE.to_vec())
    );
    assert_eq!(
        read_profile(dir.path()).expect("a directory"),
        ProfileFile::NotAFile
    );
    assert_eq!(
        read_profile(&dir.path().join("gone.mobileprovision")).expect("missing"),
        ProfileFile::Missing
    );
    #[cfg(unix)]
    {
        let fifo = dir.path().join("fifo.mobileprovision");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .expect("mkfifo runs");
        assert!(made.success(), "mkfifo {}", fifo.display());
        // Read on a thread of its own: an open that waits for a writer
        // fails the test instead of hanging it.
        let (answer, answered) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = answer.send(read_profile(&fifo).map_err(|error| error.to_string()));
        });
        assert_eq!(
            answered
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("a FIFO is answered without a writer"),
            Ok(ProfileFile::NotAFile)
        );
    }
}

/// What the build says of each plan, chosen by `remark`: an unsigned
/// bundle is named unsigned, with or without domains; an ad hoc one only
/// when the application declares domains, the Simulator's naming its
/// missing entitlements; a certificate's only when its profile's App ID
/// prefix is not the team and domains are declared.
#[test]
fn each_plan_says_what_it_signs() {
    let none = Declarations::default();
    let with = domains();
    let remark = |plan: &Plan, declarations| plan.remark("com.example.notes", declarations);
    let unsigned = Plan::unconfigured(BundlePlatform::Ios);
    assert_eq!(
        remark(&unsigned, &none).as_deref(),
        Some("No [signing.apple] identity in flui.toml: the bundle is not signed")
    );
    assert!(
        remark(&unsigned, &with).is_some_and(|text| text.contains(
            "not signed; the links of its \
                                                                 associated domains \
                                                                 (notes.example.com)"
        )),
        "{:?}",
        remark(&unsigned, &with)
    );
    let simulator = Plan::unconfigured(BundlePlatform::IosSimulator);
    assert_eq!(remark(&simulator, &none), None);
    assert!(
        remark(&simulator, &with).is_some_and(|text| text.starts_with(
            "The Simulator bundle is signed ad hoc, without the device's entitlements; the links"
        )),
        "{:?}",
        remark(&simulator, &with)
    );
    let ad_hoc_mac = Host::mac(String::new())
        .resolve(
            BundlePlatform::Macos,
            &settings(Some("-"), None, false, false),
            &none,
            Mode::Build,
        )
        .expect("an ad hoc plan");
    assert_eq!(remark(&ad_hoc_mac, &none), None);
    assert!(
        remark(&ad_hoc_mac, &with)
            .is_some_and(|text| text.starts_with("The bundle is signed ad hoc; the links")),
        "{:?}",
        remark(&ad_hoc_mac, &with)
    );

    let full = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false);
    let signed = Host::mac(ios_profile(ASSOCIATED_DOMAINS_ANY))
        .resolve(BundlePlatform::Ios, &full, &with, Mode::Build)
        .expect("a plan");
    assert_eq!(remark(&signed, &with), None);
    let other_prefix = ios_profile(ASSOCIATED_DOMAINS_ANY).replace(
        "<string>ABCDE12345.com.example.notes</string>",
        "<string>PREFIX6789.com.example.notes</string>",
    );
    let prefixed = Host::mac(other_prefix)
        .resolve(BundlePlatform::Ios, &full, &with, Mode::Build)
        .expect("a plan under another prefix");
    assert_eq!(remark(&prefixed, &none), None);
    assert_eq!(
        remark(&prefixed, &with).as_deref(),
        Some(
            "The profile's App ID prefix is PREFIX6789, not the team ABCDE12345: the \
             apple-app-site-association of notes.example.com names the application as \
             PREFIX6789.com.example.notes, the entry `flui doctor --domains` looks for on a Mac, \
             where it reads the profile"
        )
    );
}

/// A plan names the App ID prefix of the profile it decoded, the one
/// `flui doctor --domains` compares with; a plan whose profile was not
/// decoded, or that signs without one, names none. The iOS profile names
/// the prefix of an application built for both platforms.
#[test]
fn a_plan_names_the_app_id_prefix_of_its_decoded_profile() {
    let none = Declarations::default();
    let full = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false);
    let other_prefix = ios_profile("").replace(
        "<string>ABCDE12345.com.example.notes</string>",
        "<string>PREFIX6789.com.example.notes</string>",
    );
    let prefixed = Host::mac(other_prefix)
        .resolve(BundlePlatform::Ios, &full, &none, Mode::DryRun)
        .expect("a plan under another prefix");
    assert_eq!(prefixed.app_id_prefix(), Some("PREFIX6789"));
    let undecoded = Host::linux()
        .resolve(BundlePlatform::Ios, &full, &none, Mode::DryRun)
        .expect("a dry run off macOS");
    assert_eq!(undecoded.app_id_prefix(), None);
    assert_eq!(
        Plan::unconfigured(BundlePlatform::Ios).app_id_prefix(),
        None
    );

    let both = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, true);
    let mac_only = settings(Some(CERTIFICATE), Some("ABCDE12345"), false, true);
    let neither = settings(Some(CERTIFICATE), Some("ABCDE12345"), false, false);
    assert_eq!(prefixed_platform(&both), Some(BundlePlatform::Ios));
    assert_eq!(prefixed_platform(&mac_only), Some(BundlePlatform::Macos));
    assert_eq!(prefixed_platform(&neither), None);
}

/// A dry run lists the profile's decoding before the compile, the places
/// nested code is looked for with the command each item found there is
/// signed with, then the profile's copy, `codesign` with the entitlements
/// file and the verification at the published path, and the entitlements
/// plist the bundle claims; off macOS it says the profile was not read.
#[test]
fn a_dry_run_lists_the_commands_for_the_bundle_as_staged() {
    let full = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false);
    let plan = Host::mac(ios_profile(ASSOCIATED_DOMAINS_ANY))
        .resolve(BundlePlatform::Ios, &full, &domains(), Mode::DryRun)
        .expect("a plan");
    let description = plan.describe(Path::new("/out/Notes.app"), "com.example.notes", &domains());
    assert_eq!(
        description.before_compile,
        vec![
            "read /project/signing/notes.mobileprovision, refused past 1048576 bytes",
            "security cms -D -i <a temporary file holding the bytes read>",
            "security find-identity -v -p codesigning, to find the one certificate whose common \
             name contains 'Apple Development: Jane Doe (ABCDE12345)'",
        ]
    );
    assert_eq!(
        description.nested_code,
        vec![
            "Frameworks/*.framework, Frameworks/*.dylib: codesign --force --sign 'Apple \
             Development: Jane Doe (ABCDE12345)' <item>",
            "PlugIns/*.appex: codesign --force --sign 'Apple Development: Jane Doe \
             (ABCDE12345)' <item>",
        ]
    );
    assert_eq!(
        description.after_staging,
        vec![
            "write the bytes read from /project/signing/notes.mobileprovision to \
             /out/Notes.app/embedded.mobileprovision",
            "codesign --force --sign 'Apple Development: Jane Doe (ABCDE12345)' --entitlements \
             Notes.entitlements /out/Notes.app",
            "codesign --verify --deep --strict --verbose=2 /out/Notes.app",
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
    for shown in [
        "Bundle: /out/Notes.app (staged and signed in a scratch directory beside it, then moved \
         there)\n",
        "Once the bundle is staged, each nested code item found at these places is signed \
         first:\n  Frameworks/*.framework",
        "Then the bundle, shown at the path it is published at:\n  write the bytes read from ",
        "Notes.entitlements, written in the scratch directory:\n<?xml",
    ] {
        assert!(text.contains(shown), "{shown}\n{text}");
    }
    assert!(description.notes.is_empty(), "{:?}", description.notes);

    let mac = Host::mac(macos_profile(""))
        .resolve(
            BundlePlatform::Macos,
            &settings(Some(CERTIFICATE), Some("ABCDE12345"), false, true),
            &Declarations::default(),
            Mode::DryRun,
        )
        .expect("a Mac plan")
        .describe(
            Path::new("/out/Notes.app"),
            "com.example.notes",
            &Declarations::default(),
        );
    assert_eq!(
        mac.after_staging[0],
        "write the bytes read from /project/signing/notes.provisionprofile to \
         /out/Notes.app/Contents/embedded.provisionprofile"
    );
    assert_eq!(mac.nested_code.len(), 5, "{:?}", mac.nested_code);
    assert!(
        mac.nested_code[0].ends_with("--timestamp <item>")
            && mac.nested_code[1].ends_with("--options runtime --timestamp <item>"),
        "{:?}",
        mac.nested_code
    );
    assert_eq!(
        mac.notes,
        vec![
            "Each item found is searched first the same way, its code signed before it, at most \
             4 levels down: a framework's Versions/*/Frameworks, PlugIns and Helpers, a nested \
             bundle's own Contents places; no symbolic link is followed"
        ]
    );

    let off_macos = Host::linux()
        .resolve(BundlePlatform::Ios, &full, &domains(), Mode::DryRun)
        .expect("a plan")
        .describe(Path::new("/out/Notes.app"), "com.example.notes", &domains());
    assert!(
        off_macos.notes.iter().any(|note| note.starts_with(
            "The profile is decoded and checked only on macOS, where the certificate \
                 `identity` names is found in the keychain and checked against the profile:"
        )),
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
        Path::new("/out/Notes.app"),
        "com.example.notes",
        &domains(),
    );
    assert_eq!(simulator.signing, Signature::AdHoc);
    assert_eq!(simulator.entitlements, None);
    // One note: the remark with the domains, the plain one without.
    assert_eq!(
        simulator.notes,
        vec![
            "The Simulator bundle is signed ad hoc, without the device's entitlements; the \
             links of its associated domains (notes.example.com) do not open it until it is \
             signed with a certificate and a profile that allows them"
        ]
    );
    assert_eq!(
        Plan::unconfigured(BundlePlatform::IosSimulator)
            .describe(
                Path::new("/out/Notes.app"),
                "com.example.notes",
                &Declarations::default(),
            )
            .notes,
        vec!["A Simulator bundle is signed ad hoc, without the device's entitlements"]
    );
    assert_eq!(
        simulator.after_staging,
        vec![
            "codesign --force --sign - /out/Notes.app",
            "codesign --verify --deep --strict --verbose=2 /out/Notes.app",
        ]
    );
    let unsigned = Plan::unconfigured(BundlePlatform::Ios).describe(
        Path::new("/out/Notes.app"),
        "com.example.notes",
        &domains(),
    );
    assert!(unsigned.nested_code.is_empty() && unsigned.after_staging.is_empty());
}

/// Signing a staged bundle writes into it the profile bytes read when the
/// plan was resolved, not the file as it is by then, writes the
/// entitlements, signs the nested framework before the bundle and verifies
/// last; the profile is checked again against what the bundle claims then,
/// and an unsigned plan runs nothing.
#[test]
fn signing_embeds_the_bytes_checked_and_signs_inside_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let project = dir.path().join("project");
    std::fs::create_dir_all(project.join("signing")).expect("signing dir");
    std::fs::write(project.join("signing/notes.mobileprovision"), ENVELOPE).expect("profile");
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
        read_profile: &read_profile,
        decode: &|bytes| {
            assert_eq!(bytes, ENVELOPE);
            Ok(decoded.clone().into_bytes())
        },
        list_identities: &|| Ok(keychain().into_bytes()),
        clock: Clock::Fixed(SystemTime::UNIX_EPOCH + NOW),
    })
    .expect("a plan");
    // The file changes between the check and the signature.
    std::fs::write(
        project.join("signing/notes.mobileprovision"),
        b"another profile",
    )
    .expect("profile replaced");

    let mut ran: Vec<String> = Vec::new();
    let embedded = bundle.join("embedded.mobileprovision");
    plan.sign(
        &bundle,
        "com.example.notes",
        &Declarations::default(),
        &scratch,
        &mut |program: &str, args: &[OsString]| {
            // No signature seals the bundle before the profile is in it.
            assert_eq!(
                std::fs::read(&embedded).ok().as_deref(),
                Some(ENVELOPE),
                "the profile is embedded before {}",
                shell_line(program, args)
            );
            ran.push(shell_line(program, args));
            Ok(Vec::new())
        },
    )
    .expect("signed");
    let identity = Identity::try_new(CERTIFICATE).expect("identity");
    let entitlements = scratch.join("Notes.entitlements");
    assert_eq!(
        ran,
        vec![
            shell_line(
                "codesign",
                &sign_args(
                    &identity,
                    ApplePlatform::Ios,
                    &bundle.join("Frameworks/Core.framework"),
                    CodeItem::Library,
                ),
            ),
            shell_line(
                "codesign",
                &sign_args(
                    &identity,
                    ApplePlatform::Ios,
                    &bundle,
                    CodeItem::Bundle {
                        entitlements: Some(&entitlements),
                    },
                ),
            ),
            shell_line("codesign", &verify_args(&bundle)),
        ]
    );
    assert_eq!(
        std::fs::read(bundle.join("embedded.mobileprovision")).expect("embedded profile"),
        ENVELOPE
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

/// A Mac bundle embeds its profile under `Contents`, and every code item it
/// nests is signed before it: library code with the timestamp, nested
/// executables with the hardened runtime as well.
#[test]
fn a_mac_bundle_embeds_its_profile_and_signs_its_nested_code() {
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join("Notes.app");
    for nested in [
        "Contents/Frameworks/Core.framework",
        "Contents/PlugIns/Share.appex",
    ] {
        std::fs::create_dir_all(bundle.join(nested)).expect("nested code");
    }
    let identity = Identity::try_new(CERTIFICATE_SHA1).expect("identity");
    let plan = Host::mac(macos_profile(""))
        .resolve(
            BundlePlatform::Macos,
            &settings(Some(CERTIFICATE_SHA1), Some("ABCDE12345"), false, true),
            &Declarations::default(),
            Mode::Build,
        )
        .expect("a Mac plan");
    let mut ran = Vec::new();
    let embedded = bundle.join("Contents/embedded.provisionprofile");
    plan.sign(
        &bundle,
        "com.example.notes",
        &Declarations::default(),
        dir.path(),
        &mut |program: &str, args: &[OsString]| {
            assert!(
                embedded.is_file(),
                "the profile is embedded before {}",
                shell_line(program, args)
            );
            ran.push(shell_line(program, args));
            Ok(Vec::new())
        },
    )
    .expect("signed");
    assert_eq!(
        std::fs::read(bundle.join("Contents/embedded.provisionprofile")).expect("embedded"),
        ENVELOPE
    );
    let contents = bundle.join("Contents");
    assert_eq!(
        ran[..2],
        [
            shell_line(
                "codesign",
                &sign_args(
                    &identity,
                    ApplePlatform::Macos,
                    &contents.join("Frameworks/Core.framework"),
                    CodeItem::Library,
                ),
            ),
            shell_line(
                "codesign",
                &sign_args(
                    &identity,
                    ApplePlatform::Macos,
                    &contents.join("PlugIns/Share.appex"),
                    CodeItem::NestedExecutable,
                ),
            ),
        ]
    );
    assert!(ran[1].contains("--options runtime"), "{ran:#?}");
    assert_eq!(ran.len(), 4, "{ran:#?}");
}

/// A plan whose profile was not decoded, as off a Mac, signs nothing:
/// `sign` refuses before it writes or runs anything.
#[test]
fn a_plan_whose_profile_was_not_decoded_signs_nothing() {
    let plan = Host::linux()
        .resolve(
            BundlePlatform::Ios,
            &settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false),
            &Declarations::default(),
            Mode::DryRun,
        )
        .expect("a dry-run plan");
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join("Notes.app");
    std::fs::create_dir(&bundle).expect("bundle");
    let refused = plan.sign(
        &bundle,
        "com.example.notes",
        &Declarations::default(),
        dir.path(),
        &mut |_, _| panic!("no tool runs for an undecoded profile"),
    );
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.to_string().contains("which only macOS has")),
        "{refused:?}"
    );
    assert!(!bundle.join("embedded.mobileprovision").exists());
}

/// An ad hoc plan signs and verifies the bundle with `-`, and gives
/// `codesign` the bundle by its absolute path, so a bundle named from a
/// relative path starting with `-` is never read as an option.
#[test]
fn an_ad_hoc_plan_signs_by_absolute_paths() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut ran: Vec<Vec<OsString>> = Vec::new();
    Plan::unconfigured(BundlePlatform::IosSimulator)
        .sign(
            Path::new("-Notes.app"),
            "com.example.notes",
            &Declarations::default(),
            dir.path(),
            &mut |program: &str, args: &[OsString]| {
                assert_eq!(program, "codesign");
                ran.push(args.to_vec());
                Ok(Vec::new())
            },
        )
        .expect("signed ad hoc");
    let bundle = std::env::current_dir()
        .expect("a working directory")
        .join("-Notes.app");
    assert_eq!(
        ran,
        vec![
            sign_args(
                &Identity::AdHoc,
                ApplePlatform::Ios,
                &bundle,
                CodeItem::Bundle { entitlements: None }
            ),
            verify_args(&bundle),
        ]
    );
    assert!(
        ran.iter()
            .all(|args| Path::new(args.last().expect("a path")).is_absolute()),
        "{ran:?}"
    );
}

/// The expiry is checked when the plan is resolved and again when it signs,
/// both against the plan's clock, never the day the test runs: a profile
/// that expired in 2020 signs under a clock in 2019, and one valid then is
/// refused under a clock past it.
#[test]
fn signing_checks_the_expiry_against_the_clock_the_plan_was_resolved_with() {
    /// 2019-01-01T00:00:00Z.
    const BEFORE: Duration = Duration::from_hours(429_528);
    let resolve = |expires: &str, clock: Clock| {
        let decoded = profile_plist(
            ApplePlatform::Ios,
            "ABCDE12345.com.example.notes",
            expires,
            "",
        );
        Plan::resolve(&Request {
            platform: BundlePlatform::Ios,
            settings: Some(&settings(
                Some(CERTIFICATE),
                Some("ABCDE12345"),
                true,
                false,
            )),
            project_dir: Path::new("/project"),
            bundle_identifier: "com.example.notes",
            declarations: &Declarations::default(),
            mode: Mode::Build,
            host_signs: true,
            read_profile: &|_| Ok(ProfileFile::Read(ENVELOPE.to_vec())),
            decode: &|_| Ok(decoded.clone().into_bytes()),
            list_identities: &|| Ok(keychain().into_bytes()),
            clock,
        })
    };
    let dir = tempfile::tempdir().expect("temp dir");
    let bundle = dir.path().join("Notes.app");
    std::fs::create_dir(&bundle).expect("bundle");
    let plan = resolve(
        "2020-01-01T00:00:00Z",
        Clock::Fixed(SystemTime::UNIX_EPOCH + BEFORE),
    )
    .expect("valid in 2019");
    plan.sign(
        &bundle,
        "com.example.notes",
        &Declarations::default(),
        dir.path(),
        &mut |_, _| Ok(Vec::new()),
    )
    .expect("signed under the plan's clock");
    assert_eq!(
        resolve(
            "2020-01-01T00:00:00Z",
            Clock::Fixed(SystemTime::UNIX_EPOCH + NOW)
        ),
        Err(Error::Profile {
            path: PathBuf::from("/project/signing/notes.mobileprovision"),
            refusal: Refusal::Expired {
                on: "2020-01-01T00:00:00Z".to_owned()
            },
        })
    );
}

/// App Store Connect takes what an App Store profile signs, which names no
/// device; an archive signed otherwise is still made, and the build says why
/// no store takes it. A dry run that cannot decode the profile says nothing.
#[test]
fn an_archive_no_store_takes_is_said_to_be_one() {
    let device = |host: &Host, settings: &Settings, mode| {
        host.resolve(
            BundlePlatform::Ios,
            settings,
            &Declarations::default(),
            mode,
        )
        .expect("a plan")
        .store_remark()
    };
    let signed = settings(Some(CERTIFICATE), Some("ABCDE12345"), true, false);
    let with = |key: &str| {
        Host::mac(ios_profile("").replace(
            "\t<key>TeamIdentifier</key>",
            &format!("{key}\t<key>TeamIdentifier</key>"),
        ))
    };
    let listed =
        "\t<key>ProvisionedDevices</key>\n\t<array>\n\t\t<string>00008030</string>\n\t</array>\n";
    for (case, host, settings, said) in [
        ("an App Store profile", with(""), &signed, None),
        (
            "a listed device",
            with(listed),
            &signed,
            Some("allows devices"),
        ),
        (
            "every device",
            with("\t<key>ProvisionsAllDevices</key>\n\t<true/>\n"),
            &signed,
            Some("allows devices"),
        ),
        (
            "no signing",
            with(""),
            &Settings::default(),
            Some("no provisioning profile"),
        ),
    ] {
        let remark = device(&host, settings, Mode::Build);
        match (&remark, said) {
            (None, None) => {}
            (Some(remark), Some(said)) if remark.contains(said) => {}
            _ => panic!("{case}: {remark:?}"),
        }
    }
    assert_eq!(device(&Host::linux(), &signed, Mode::DryRun), None);
}
