#[cfg(unix)]
use crate::hold::hold_for;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use super::Signing;
use super::identity::{Architecture, identity_name, package_version};
use super::logo::{project_logo_dir, read_logos};
use super::manifest::{Capabilities, Extensions, ManifestFacts, appx_manifest, oldest_build};
use super::publisher::Publisher;
use super::signing::{CERTIFICATE_PASSWORD_ENV, Signer, SigningKey, Thumbprint};
use super::tools::{Packager, ToolSearch};
use super::{DeclaredPackage, Error, Identity, LAYOUT_MARKER, Logo, LogoSource, Plan, stage};
use crate::build::app_version::AppVersionError;
use crate::build::assets::PackagedAsset;
use crate::build::error::BuildError;
#[cfg(unix)]
use crate::build::error::BuildResult;
use crate::build::platform::Profile;
use crate::build::png::SIGNATURE;
use crate::config::{FluiConfig, Project};
use crate::declarations::Declarations;

/// What an application with one URL scheme and two file types declares.
fn opening_declarations() -> Declarations {
    Declarations::of_table(
        "notes",
        "schema = 3\nurl-schemes = [\"notes\"]\n\
         [[file-types]]\nextension = \"note\"\nmime = \"application/x-notes-note\"\n\
         name = \"Note & Sketch\"\n\
         [[file-types]]\nextension = \"png\"\nmime = \"image/png\"\nname = \"Image\"\n",
    )
}

fn identity(publisher: Option<&Publisher>) -> Identity {
    Identity::try_new(
        "com.example.my_notes",
        [1, 4, 2, 0],
        publisher,
        "x86_64-pc-windows-msvc",
    )
    .expect("an identity")
}

fn manifest(identity: &Identity, shown_name: &str, declarations: &Declarations) -> String {
    appx_manifest(&ManifestFacts {
        identity,
        shown_name,
        executable: "notes.exe",
        oldest_build: oldest_build(0),
        extensions: &Extensions::try_new(declarations).expect("the extensions"),
        capabilities: &Capabilities::from_declarations(declarations),
        languages: None,
    })
}

/// The package states each language the application declares, its fallback
/// first, which Windows takes for the package's default.
#[test]
fn the_manifest_states_the_declared_languages() {
    let languages = crate::languages::Languages::try_from(vec!["fr".to_owned(), "ar".to_owned()])
        .expect("languages");
    let defaults = Declarations::default();
    let text = appx_manifest(&ManifestFacts {
        identity: &identity(None),
        shown_name: "Notes",
        executable: "notes.exe",
        oldest_build: oldest_build(0),
        extensions: &Extensions::try_new(&defaults).expect("the extensions"),
        capabilities: &Capabilities::from_declarations(&defaults),
        languages: Some(&languages),
    });
    assert!(
        text.contains(
            "  <Resources>\n    <Resource Language=\"fr\"/>\n    <Resource Language=\"ar\"/>\n  \
             </Resources>\n"
        ),
        "{text}"
    );
}

/// Declared Windows capabilities (schema 5) appear in `<Capabilities>` in the
/// XSD order Windows requires: standard `<Capability>`, restricted
/// `<rescap:Capability>` (deduplicating `runFullTrust`), then `<DeviceCapability>`.
#[test]
fn the_manifest_renders_declared_windows_capabilities_in_xsd_order() {
    let declarations = Declarations::of_table(
        "notes",
        "schema = 5\n\
         [windows]\n\
         capabilities = [\"picturesLibrary\", \"internetClient\"]\n\
         restricted-capabilities = [\"broadFileSystemAccess\", \"runFullTrust\"]\n\
         device-capabilities = [\"webcam\", \"microphone\"]\n",
    );
    let text = manifest(&identity(None), "Notes", &declarations);
    assert!(
        text.contains(
            "  <Capabilities>\n    \
             <Capability Name=\"internetClient\"/>\n    \
             <Capability Name=\"picturesLibrary\"/>\n    \
             <rescap:Capability Name=\"broadFileSystemAccess\"/>\n    \
             <rescap:Capability Name=\"runFullTrust\"/>\n    \
             <DeviceCapability Name=\"microphone\"/>\n    \
             <DeviceCapability Name=\"webcam\"/>\n  \
             </Capabilities>\n"
        ),
        "{text}"
    );
}

/// The whole manifest of a signed package of an application that opens a
/// scheme and two file types is the golden, so a namespace, an attribute or
/// an element dropped or hard-coded again shows; an application that opens
/// nothing has no `Extensions` element.
#[test]
fn the_manifest_matches_its_golden() {
    let publisher =
        Publisher::try_new("CN=Example Corp, O=Example Corp, C=US").expect("a publisher");
    let signed = manifest(
        &identity(Some(&publisher)),
        "My Notes",
        &opening_declarations(),
    );
    insta::assert_snapshot!("appx_manifest", signed);

    let plain = manifest(&identity(None), "My Notes", &Declarations::default());
    assert!(!plain.contains("Extensions"), "{plain}");
    insta::assert_snapshot!("appx_manifest_without_extensions", plain);
}

/// The attribute `name` of `node`, which must be there.
fn attribute<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> &'a str {
    node.attribute(name)
        .unwrap_or_else(|| panic!("{} has no {name}", node.tag_name().name()))
}

const FOUNDATION: &str = "http://schemas.microsoft.com/appx/manifest/foundation/windows10";
const UAP: &str = "http://schemas.microsoft.com/appx/manifest/uap/windows10";
const RESCAP: &str =
    "http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities";

/// The manifest parses as XML and holds what `makeappx` checks of it: the
/// root in the foundation namespace, `Identity`'s four attributes in their
/// grammar, one full-trust `Application`, `runFullTrust`, and each logo it
/// names present in the staged layout. A shown name holding `&`, `<` and `"`
/// reads back as written. No XSD validator of the manifest schema runs on
/// Linux, so the schema's rules are asserted one by one here and the
/// packager's own check is owed to a Windows run.
#[test]
fn the_manifest_has_the_structure_the_packager_checks() {
    let shown = "R&D <Notes> \"β\"";
    let text = manifest(&identity(None), shown, &opening_declarations());
    let document = roxmltree::Document::parse(&text).expect("the manifest is XML");
    let root = document.root_element();
    assert_eq!(
        (root.tag_name().namespace(), root.tag_name().name()),
        (Some(FOUNDATION), "Package")
    );

    let identity = root
        .children()
        .find(|node| node.has_tag_name((FOUNDATION, "Identity")))
        .expect("an Identity");
    let name = attribute(identity, "Name");
    assert!(
        (3..=50).contains(&name.len())
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-')),
        "{name}"
    );
    let version: Vec<u32> = attribute(identity, "Version")
        .split('.')
        .map(|part| part.parse::<u32>().expect("a number"))
        .collect();
    assert!(
        version.len() == 4 && version.iter().all(|part| *part <= 65_535),
        "{version:?}"
    );
    assert_eq!(attribute(identity, "ProcessorArchitecture"), "x64");
    assert_eq!(
        attribute(identity, "Publisher"),
        "CN=com.example.my-notes, OID.2.25.311729368913984317654407730594956997722=1"
    );

    let applications: Vec<_> = document
        .descendants()
        .filter(|node| node.has_tag_name((FOUNDATION, "Application")))
        .collect();
    assert_eq!(applications.len(), 1);
    assert_eq!(
        attribute(applications[0], "EntryPoint"),
        "Windows.FullTrustApplication"
    );
    assert_eq!(attribute(applications[0], "Executable"), "notes.exe");
    assert!(
        document.descendants().any(|node| {
            node.has_tag_name((RESCAP, "Capability"))
                && node.attribute("Name") == Some("runFullTrust")
        }),
        "runFullTrust"
    );

    let visual = document
        .descendants()
        .find(|node| node.has_tag_name((UAP, "VisualElements")))
        .expect("VisualElements");
    assert_eq!(attribute(visual, "DisplayName"), shown);
    let display_name = document
        .descendants()
        .find(|node| node.has_tag_name((FOUNDATION, "DisplayName")))
        .and_then(|node| node.text());
    assert_eq!(display_name, Some(shown));
    let type_names: Vec<&str> = document
        .descendants()
        .filter(|node| node.has_tag_name((UAP, "DisplayName")))
        .filter_map(|node| node.text())
        .collect();
    assert_eq!(type_names, ["Note & Sketch", "Image"]);
    let protocols: Vec<&str> = document
        .descendants()
        .filter(|node| node.has_tag_name((UAP, "Protocol")))
        .map(|node| attribute(node, "Name"))
        .collect();
    assert_eq!(protocols, ["notes"]);

    // Every logo the manifest names is in the layout `stage` writes.
    let output = tempfile::tempdir().expect("a temporary directory");
    let project = tempfile::tempdir().expect("a temporary directory");
    let executable = project.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    let logos = read_logos(project.path()).expect("FLUI's logos");
    let content =
        stage(&output.path().join("msix"), &executable, &[], &text, &logos).expect("the layout");
    let named: Vec<&str> = document
        .descendants()
        .filter(|node| node.has_tag_name((FOUNDATION, "Logo")))
        .filter_map(|node| node.text())
        .chain([
            attribute(visual, "Square150x150Logo"),
            attribute(visual, "Square44x44Logo"),
        ])
        .collect();
    assert_eq!(named.len(), 3);
    for logo in named {
        let path: PathBuf = logo.split('\\').collect();
        assert!(content.join(&path).is_file(), "{logo}");
    }
}

/// A declared publisher reaches `Identity`'s `Publisher` as written and
/// `PublisherDisplayName` as its unquoted `CN`, each escaped, so `&`, `,`
/// and `"` read back from the XML as the publisher holds them.
#[test]
fn a_declared_publisher_reads_back_from_the_manifest() {
    for (declared, display) in [
        ("CN=R&D Corp", "R&D Corp"),
        ("CN=\"Example, Inc.\", C=US", "Example, Inc."),
        ("O=Example, CN=Example", "Example"),
        ("CN=\"Foo \"\"Bar\"\"\"", "Foo \"Bar\""),
    ] {
        let publisher = Publisher::try_new(declared).expect("a publisher");
        let text = manifest(
            &identity(Some(&publisher)),
            "Notes",
            &Declarations::default(),
        );
        let document = roxmltree::Document::parse(&text).expect("the manifest is XML");
        let identity = document
            .descendants()
            .find(|node| node.has_tag_name((FOUNDATION, "Identity")))
            .expect("an Identity");
        assert_eq!(attribute(identity, "Publisher"), declared);
        let shown = document
            .descendants()
            .find(|node| node.has_tag_name((FOUNDATION, "PublisherDisplayName")))
            .and_then(|node| node.text());
        assert_eq!(shown, Some(display), "{declared}");
    }
}

/// The publisher grammar: relative names in any order with a `CN` among
/// them, `""` inside quotes, a `CN` of at most 256 characters; each refusal
/// names the rule it breaks.
#[test]
fn a_publisher_is_a_distinguished_name_with_a_common_name() {
    let long_cn = |chars: usize| format!("CN={}", "a".repeat(chars));
    for (publisher, accepted) in [
        ("CN=Example".to_owned(), true),
        (
            "CN=Example Corp, O=Example Corp, L=Redmond, S=Washington, C=US".to_owned(),
            true,
        ),
        ("CN=\"Example, Inc.\", C=US".to_owned(), true),
        ("CN=Example, OID.1.3.6.1.4.1.311=1".to_owned(), true),
        ("O=Example, CN=Example".to_owned(), true),
        ("CN=\"Foo \"\"Bar\"\"\"".to_owned(), true),
        (long_cn(256), true),
        (long_cn(257), false),
        ("O=Example Corp".to_owned(), false),
        ("Example Corp".to_owned(), false),
        ("CN=".to_owned(), false),
        ("CN=\"\"".to_owned(), false),
        ("CN=a,O=b".to_owned(), false),
        ("CN=a; O=b".to_owned(), false),
        ("CN=a, XX=b".to_owned(), false),
        ("CN=a, OID.1=3".to_owned(), false),
        ("CN=a, OID.1.02=3".to_owned(), false),
        ("CN=\"unclosed".to_owned(), false),
        ("CN=\"a\"\"".to_owned(), false),
        ("CN=a\u{1}b".to_owned(), false),
        // A multi-valued name, and each other character an unquoted value
        // does not hold.
        ("CN=a+O=b".to_owned(), false),
        ("CN=a+b".to_owned(), false),
        ("CN=a=b".to_owned(), false),
        ("CN=a<b".to_owned(), false),
        ("CN=a>b".to_owned(), false),
        ("CN=a#b".to_owned(), false),
        ("CN=a\"b".to_owned(), false),
        ("CN=\"a+b=<>#;\"".to_owned(), true),
        // The schema's pattern is case-sensitive.
        ("cn=x".to_owned(), false),
        ("CN=a, o=b".to_owned(), false),
        ("CN=a, OID.1..2=3".to_owned(), false),
        ("CN=a, OID.1.=3".to_owned(), false),
        ("CN=\"a\"b".to_owned(), false),
        // At most 8192 characters in all.
        (format!("CN=a, O={}", "b".repeat(8192 - 8)), true),
        (format!("CN=a, O={}", "b".repeat(8192 - 7)), false),
        // A `CN` counts characters, not bytes.
        (format!("CN={}", "é".repeat(256)), true),
        (format!("CN={}", "é".repeat(257)), false),
        // A `CN` of white space alone shows no publisher.
        ("CN= ".to_owned(), false),
        ("CN=\"   \"".to_owned(), false),
        ("O=Example, CN=\"  \"".to_owned(), false),
        ("CN=\" a \"".to_owned(), true),
    ] {
        assert_eq!(
            Publisher::try_new(publisher.as_str()).is_ok(),
            accepted,
            "{publisher:?}"
        );
    }
    assert_eq!(
        Publisher::try_new("O=Example, CN=\"Example, Inc.\"")
            .expect("a publisher")
            .common_name(),
        "Example, Inc."
    );
    let reason = |publisher: &str| match Publisher::try_new(publisher) {
        Err(Error::Publisher { reason, .. }) => reason,
        other => panic!("{publisher}: {other:?}"),
    };
    // With two `CN`s, the first is the one the package shows.
    assert_eq!(
        Publisher::try_new("CN=First, CN=Second")
            .expect("a publisher")
            .common_name(),
        "First"
    );
    assert!(reason("O=Example").contains("names no `CN`"));
    assert!(reason(&long_cn(257)).contains("at most 256"));
    assert!(reason("CN=\"  \"").contains("only white space"));
    assert!(reason(&format!("CN=a, O={}", "b".repeat(8192 - 7))).contains("1 to 8192"));

    // A publisher `flui.toml` holds is checked when the file loads.
    let refused = toml::from_str::<FluiConfig>(&config("[signing.windows]\npublisher = \"O=x\"\n"));
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.to_string().contains("names no `CN`")),
        "{refused:?}"
    );
}

/// An id or a version MSIX refuses is refused with the rule it breaks; a
/// test package's publisher carries the organization ID of an unsigned
/// package.
#[test]
fn an_identity_msix_refuses_is_refused() {
    assert_eq!(
        identity_name("com.example.my_notes").as_deref(),
        Ok("com.example.my-notes")
    );
    let fifty = format!("com.{}", "a".repeat(46));
    assert_eq!(fifty.len(), 50);
    for (id, accepted) in [
        ("a.b".to_owned(), true),
        (fifty.clone(), true),
        ("ab".to_owned(), false),
        (format!("{fifty}a"), false),
        ("com.example.nötes".to_owned(), false),
        ("com.example notes".to_owned(), false),
        // The strings the schema prohibits, in any case.
        ("con".to_owned(), false),
        ("CON".to_owned(), false),
        ("nul.app".to_owned(), false),
        ("Com1.app".to_owned(), false),
        ("lpt9.app".to_owned(), false),
        ("conx.app".to_owned(), true),
        ("com.example.con".to_owned(), true),
        ("com.example.".to_owned(), false),
        ("xn--a.b".to_owned(), false),
        ("xn__a.b".to_owned(), false),
        ("com.xn__notes".to_owned(), false),
        ("com.axn__notes".to_owned(), true),
    ] {
        let named = identity_name(&id);
        assert!(
            if accepted {
                named.is_ok()
            } else {
                matches!(named, Err(Error::IdentityName { .. }))
            },
            "{id}: {named:?}"
        );
    }
    // `[app] id` takes a label `xn__…`, which the package name reads as an
    // internationalized label; the declared package refuses it.
    let xn = Project {
        config: toml::from_str(
            "[app]\nname = \"notes\"\nid = \"com.xn__notes\"\nversion = \"1.0.0\"\n",
        )
        .expect("a flui.toml"),
        dir: PathBuf::from("."),
    };
    let refused = DeclaredPackage::try_new(
        &xn,
        Profile::Debug,
        "x86_64-pc-windows-msvc",
        false,
        &|_| None,
    );
    assert!(
        matches!(&refused, Err(Error::IdentityName { id, .. }) if id == "com.xn__notes"),
        "{refused:?}"
    );

    assert_eq!(package_version([1, 4, 2, 0]).as_deref(), Ok("1.4.2.0"));
    assert_eq!(
        package_version([65_535, 0, 0, 65_535]).as_deref(),
        Ok("65535.0.0.65535")
    );
    for (version, part) in [
        ([65_536, 0, 0, 0], "major"),
        ([1, 65_536, 0, 0], "minor"),
        ([1, 0, 65_536, 0], "patch"),
    ] {
        assert!(
            matches!(
                package_version(version),
                Err(Error::VersionPart { part: refused, value: 65_536, .. }) if refused == part
            ),
            "{version:?}"
        );
    }
    assert_eq!(
        package_version([1, 0, 0, 65_536]),
        Err(Error::Revision { build: 65_536 })
    );

    let test_package = identity(None);
    assert!(test_package.is_test_package());
    assert_eq!(
        test_package.publisher(),
        "CN=com.example.my-notes, OID.2.25.311729368913984317654407730594956997722=1"
    );
    assert_eq!(
        test_package.package_file_name(),
        "com.example.my-notes_1.4.2.0_x64.msix"
    );
    let declared = Publisher::try_new("CN=Example").expect("a publisher");
    assert!(!identity(Some(&declared)).is_test_package());
    assert_eq!(identity(Some(&declared)).publisher(), "CN=Example");
}

/// The package version follows the other packagers: a release build of a
/// pre-release needs `[app] build`, which becomes the fourth part when it
/// fits; a version without one ends in `.0`.
#[test]
fn the_package_version_follows_the_other_packagers() {
    let file_name = |app: &str, profile: Profile| {
        DeclaredPackage::try_new(
            &project_with_app(Path::new("."), app, ""),
            profile,
            "x86_64-pc-windows-msvc",
            false,
            &|_| None,
        )
        .map(|declared| declared.identity().package_file_name())
    };
    assert_eq!(
        file_name("version = \"1.4.2\"\n", Profile::Release).as_deref(),
        Ok("com.example.my-notes_1.4.2.0_x64.msix")
    );
    assert_eq!(
        file_name("version = \"1.4.2-beta.1\"\n", Profile::Debug).as_deref(),
        Ok("com.example.my-notes_1.4.2.0_x64.msix")
    );
    assert!(matches!(
        file_name("version = \"1.4.2-beta.1\"\n", Profile::Release),
        Err(Error::Version(
            AppVersionError::PreReleaseWithoutBuild { .. }
        ))
    ));
    assert_eq!(
        file_name("version = \"1.4.2-beta.1\"\nbuild = 7\n", Profile::Release).as_deref(),
        Ok("com.example.my-notes_1.4.2.7_x64.msix")
    );
    assert_eq!(
        file_name("version = \"1.4.2\"\nbuild = 65535\n", Profile::Release).as_deref(),
        Ok("com.example.my-notes_1.4.2.65535_x64.msix")
    );
    assert_eq!(
        file_name("version = \"1.4.2\"\nbuild = 65536\n", Profile::Release),
        Err(Error::Revision { build: 65_536 })
    );
}

/// A URL scheme is a `uap:Protocol` name of at most 2048 characters: one of
/// 2048 is written, one of 2049 is refused naming it.
#[test]
fn a_protocol_name_is_at_most_2048_characters() {
    let opening = |chars: usize| {
        Declarations::of_table(
            "notes",
            &format!("schema = 3\nurl-schemes = [\"{}\"]\n", "a".repeat(chars)),
        )
    };
    let longest = Extensions::try_new(&opening(2048)).expect("the extensions");
    let capabilities = Capabilities::from_declarations(&Declarations::default());
    let text = appx_manifest(&ManifestFacts {
        identity: &identity(None),
        shown_name: "Notes",
        executable: "notes.exe",
        oldest_build: oldest_build(0),
        extensions: &longest,
        capabilities: &capabilities,
        languages: None,
    });
    assert!(
        text.contains(&format!("<uap:Protocol Name=\"{}\"/>", "a".repeat(2048))),
        "{text}"
    );
    let refused = Extensions::try_new(&opening(2049));
    assert!(
        matches!(&refused, Err(Error::ProtocolName { scheme }) if scheme.len() == 2049),
        "{refused:?}"
    );
}

/// The three Windows architectures MSIX names, and none other.
#[test]
fn the_architecture_is_the_targets() {
    for (triple, architecture, name) in [
        ("x86_64-pc-windows-msvc", Architecture::X64, "x64"),
        ("aarch64-pc-windows-msvc", Architecture::Arm64, "arm64"),
        ("i686-pc-windows-msvc", Architecture::X86, "x86"),
    ] {
        let of_triple = Architecture::of_triple(triple).expect("an architecture");
        assert_eq!((of_triple, of_triple.as_str()), (architecture, name));
    }
    assert!(matches!(
        Architecture::of_triple("thumbv7a-pc-windows-msvc"),
        Err(Error::Architecture { .. })
    ));
}

/// A project logo is read only when it is a file of at most 1 MiB that
/// starts as a PNG does: its signature, then its whole 13-byte `IHDR`
/// chunk. A missing one is FLUI's; a symbolic link to nothing is refused.
/// The layout stages a project logo's own bytes.
#[test]
fn a_project_logo_is_a_png_file() {
    let project = tempfile::tempdir().expect("a temporary directory");
    let own = project_logo_dir(project.path());
    std::fs::create_dir_all(&own).expect("the logo directory");
    let store = own.join(Logo::Store.file_name());
    // A signature, then an `IHDR` chunk of 13 bytes of data and its CRC.
    let mut ihdr = SIGNATURE.to_vec();
    ihdr.extend_from_slice(&13_u32.to_be_bytes());
    ihdr.extend_from_slice(b"IHDR");
    ihdr.extend_from_slice(&[0; 13 + 4]);
    // The project's own bytes, which no logo of FLUI's holds.
    let mut own_png = ihdr.clone();
    own_png.extend_from_slice(b"the project's own logo");
    std::fs::write(&store, &own_png).expect("a logo");
    let logos = read_logos(project.path()).expect("the logos");
    assert_eq!(
        logos
            .iter()
            .map(|file| (file.logo, file.source))
            .collect::<Vec<_>>(),
        [
            (Logo::Store, LogoSource::Project),
            (Logo::Square150, LogoSource::Default),
            (Logo::Square44, LogoSource::Default),
        ]
    );
    let output = tempfile::tempdir().expect("a temporary directory");
    let executable = project.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    let content = stage(
        &output.path().join("msix"),
        &executable,
        &[],
        "<Package/>",
        &logos,
    )
    .expect("the layout");
    assert_eq!(
        std::fs::read(content.join("Assets").join(Logo::Store.file_name())).expect("the logo"),
        own_png
    );

    // Exactly 1 MiB is a logo.
    let mut largest = ihdr.clone();
    largest.resize(1024 * 1024, 0);
    std::fs::write(&store, &largest).expect("a logo");
    assert!(read_logos(project.path()).is_ok());

    let mut oversized = largest.clone();
    oversized.push(0);
    let mut without_ihdr = SIGNATURE.to_vec();
    without_ihdr.extend_from_slice(b"\0\0\0\x0dIDAT");
    without_ihdr.resize(64, 0);
    let mut truncated = ihdr.clone();
    truncated.truncate(SIGNATURE.len() + 8 + 5);
    let mut length_12 = ihdr.clone();
    length_12[SIGNATURE.len()..SIGNATURE.len() + 4].copy_from_slice(&12_u32.to_be_bytes());
    length_12.resize(64, 0);
    for (case, bytes) in [
        ("empty", Vec::new()),
        ("a GIF", b"GIF89a".to_vec()),
        ("a signature alone", SIGNATURE.to_vec()),
        ("no IHDR", without_ihdr),
        ("an IHDR cut short", truncated),
        ("an IHDR of 12 bytes", length_12),
        ("over 1 MiB", oversized),
    ] {
        std::fs::write(&store, &bytes).expect("a logo");
        let refused = read_logos(project.path());
        assert!(
            matches!(&refused, Err(Error::Logo { path, .. }) if *path == store),
            "{case}: {refused:?}"
        );
    }
    std::fs::remove_file(&store).expect("the file goes");
    std::fs::create_dir(&store).expect("a directory in its place");
    let refused = read_logos(project.path());
    assert!(
        matches!(&refused, Err(Error::Logo { reason, .. }) if reason.contains("not a file")),
        "{refused:?}"
    );

    #[cfg(unix)]
    {
        std::fs::remove_dir(&store).expect("the directory goes");
        std::os::unix::fs::symlink(own.join("gone.png"), &store).expect("a symbolic link");
        let refused = read_logos(project.path());
        assert!(
            matches!(
                &refused,
                Err(Error::Logo { path, reason }) if *path == store && reason.contains("gone.png")
            ),
            "{refused:?}"
        );
    }
}

/// The layout holds the marker, and under `layout/` the executable, the
/// manifest, the three logos and the assets; a new layout replaces what an
/// earlier build's held. A directory the build did not make is refused and
/// kept, a symbolic link too.
#[test]
fn the_layout_holds_the_package_and_replaces_only_its_own() {
    let project = tempfile::tempdir().expect("a temporary directory");
    let executable = project.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    std::fs::create_dir_all(project.path().join("assets")).expect("the assets directory");
    let asset = project.path().join("assets").join("logo.txt");
    std::fs::write(&asset, b"asset").expect("an asset");
    let assets = [PackagedAsset {
        key: "assets/logo.txt".to_owned(),
        source: asset,
    }];
    let logos = read_logos(project.path()).expect("FLUI's logos");
    let output = tempfile::tempdir().expect("a temporary directory");
    let layout = output.path().join("msix");

    let content = stage(&layout, &executable, &assets, "<Package/>", &logos).expect("the layout");
    assert_eq!(content, layout.join("layout"));
    assert!(layout.join(LAYOUT_MARKER).is_file());
    assert_eq!(
        std::fs::read(content.join("notes.exe")).expect("the executable"),
        b"MZ"
    );
    assert_eq!(
        std::fs::read_to_string(content.join("AppxManifest.xml")).expect("the manifest"),
        "<Package/>"
    );
    for logo in Logo::ALL {
        let bytes = std::fs::read(content.join("Assets").join(logo.file_name())).expect("a logo");
        assert_eq!(bytes, logo.default_png(), "{}", logo.file_name());
        assert!(bytes.len() < 4096, "{}", logo.file_name());
    }
    assert_eq!(
        std::fs::read(content.join("flui_assets").join("assets").join("logo.txt"))
            .expect("the asset"),
        b"asset"
    );

    // An earlier build's files go.
    std::fs::write(content.join("stale.txt"), b"stale").expect("a stale file");
    stage(&layout, &executable, &[], "<Other/>", &logos).expect("the layout");
    assert!(!content.join("stale.txt").exists());
    assert!(!content.join("flui_assets").exists());

    // A directory without the marker is not the build's.
    let foreign = output.path().join("foreign");
    std::fs::create_dir_all(&foreign).expect("a directory");
    std::fs::write(foreign.join("mine.txt"), b"mine").expect("a file of its own");
    let refused = stage(&foreign, &executable, &[], "<Package/>", &logos);
    assert!(
        matches!(
            &refused,
            Err(BuildError::Msix(Error::LayoutNotOurs { layout })) if *layout == foreign
        ),
        "{refused:?}"
    );
    assert!(
        refused
            .expect_err("refused")
            .to_string()
            .contains(&foreign.display().to_string())
    );
    assert_eq!(
        std::fs::read(foreign.join("mine.txt")).expect("kept"),
        b"mine"
    );
    assert!(!foreign.join(LAYOUT_MARKER).exists());

    #[cfg(unix)]
    {
        let link = output.path().join("link");
        std::os::unix::fs::symlink(&layout, &link).expect("a symbolic link");
        let refused = stage(&link, &executable, &[], "<Package/>", &logos);
        assert!(
            matches!(refused, Err(BuildError::Msix(Error::LayoutNotOurs { .. }))),
            "{refused:?}"
        );
        assert!(layout.join(LAYOUT_MARKER).is_file());
    }
}

/// The `flui.toml` of the notes application, with `extra` appended.
fn config(extra: &str) -> String {
    config_with_app("version = \"1.4.2\"\n", extra)
}

/// A `flui.toml` whose `[app]` table ends with `app` and that has `extra`.
fn config_with_app(app: &str, extra: &str) -> String {
    format!(
        "[app]\nname = \"notes\"\nid = \"com.example.my_notes\"\n{app}\
         [build]\ntarget_platforms = [\"windows\"]\n{extra}"
    )
}

fn project(dir: &Path, extra: &str) -> Project {
    project_with_app(dir, "version = \"1.4.2\"\n", extra)
}

fn project_with_app(dir: &Path, app: &str, extra: &str) -> Project {
    Project {
        config: toml::from_str(&config_with_app(app, extra)).expect("a flui.toml"),
        dir: dir.to_path_buf(),
    }
}

/// A search that finds nothing but what `path` holds, with no SDK.
fn search_in(windows: bool, path: &Path) -> ToolSearch {
    ToolSearch {
        windows,
        path: Some(path.as_os_str().to_owned()),
        program_files_x86: None,
        host_architecture: Architecture::X64,
    }
}

/// The package of `project` built for x64 as a debug build, on a host that
/// is Windows when `windows`, with `env` as its environment.
fn declared(
    project: &Project,
    windows: bool,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> DeclaredPackage {
    DeclaredPackage::try_new(
        project,
        Profile::Debug,
        "x86_64-pc-windows-msvc",
        windows,
        env,
    )
    .expect("a declared package")
}

/// With no packager the build is refused before it compiles, naming both
/// tools, and nothing is staged.
#[test]
fn without_a_packager_the_plan_is_refused() {
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let empty = tempfile::tempdir().expect("a temporary directory");
    let output = tempfile::tempdir().expect("a temporary directory");
    for windows in [false, true] {
        assert_eq!(Packager::find(&search_in(windows, empty.path())), None);
        let refused = Plan::try_new(
            declared(&project(project_dir.path(), ""), windows, &|_| None),
            &Declarations::default(),
            output.path(),
            &search_in(windows, empty.path()),
        );
        let Err(BuildError::Msix(error @ Error::NoPackager)) = refused else {
            panic!("no packager: {refused:?}");
        };
        let message = error.to_string();
        assert!(
            message.contains("makeappx") && message.contains("makemsix"),
            "{message}"
        );
    }
    assert!(!output.path().join("msix").exists());
}

/// Every refusal the project decides is made by the plan, before anything
/// compiles, and nothing is staged: a directory at `<output>/msix` the
/// build did not make, which is kept; a logo that is not a PNG; an asset
/// directory the build refuses; a URL scheme longer than a protocol's
/// name; and a signing key on a host without `signtool`.
#[cfg(unix)]
#[test]
fn the_plan_refuses_what_the_project_decides() {
    let bin = tempfile::tempdir().expect("a temporary directory");
    stand_in(bin.path(), "makemsix", "exit 0\n");
    let search = search_in(false, bin.path());
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let output = tempfile::tempdir().expect("a temporary directory");
    let plan = |output: &Path, declarations: &Declarations| {
        Plan::try_new(
            declared(&project(project_dir.path(), ""), false, &|_| None),
            declarations,
            output,
            &search,
        )
    };
    plan(output.path(), &Declarations::default()).expect("a plan");

    let foreign = output.path().join("msix");
    std::fs::create_dir_all(&foreign).expect("a directory");
    std::fs::write(foreign.join("mine.txt"), b"mine").expect("a file of its own");
    assert!(matches!(
        plan(output.path(), &Declarations::default()),
        Err(BuildError::Msix(Error::LayoutNotOurs { .. }))
    ));
    assert!(foreign.join("mine.txt").is_file());

    let fresh = tempfile::tempdir().expect("a temporary directory");
    let too_long = Declarations::of_table(
        "notes",
        &format!("schema = 3\nurl-schemes = [\"{}\"]\n", "a".repeat(2049)),
    );
    assert!(matches!(
        plan(fresh.path(), &too_long),
        Err(BuildError::Msix(Error::ProtocolName { .. }))
    ));

    let own = project_logo_dir(project_dir.path());
    std::fs::create_dir_all(&own).expect("the logo directory");
    std::fs::write(own.join("StoreLogo.png"), b"GIF89a").expect("a logo");
    assert!(matches!(
        plan(fresh.path(), &Declarations::default()),
        Err(BuildError::Msix(Error::Logo { .. }))
    ));
    std::fs::remove_file(own.join("StoreLogo.png")).expect("the logo goes");

    // The assets are read from the project's `flui.toml` on disk.
    std::fs::write(
        project_dir.path().join("flui.toml"),
        config("[assets]\ndirectories = [\"missing\"]\n"),
    )
    .expect("a flui.toml");
    let refused = plan(fresh.path(), &Declarations::default());
    assert!(
        matches!(&refused, Err(BuildError::InvalidConfig { reason, .. }) if reason.contains("missing")),
        "{refused:?}"
    );
    std::fs::remove_file(project_dir.path().join("flui.toml")).expect("the flui.toml goes");

    // A key on a Windows host whose SDK has `makeappx` but no `signtool`.
    let sdk = tempfile::tempdir().expect("a temporary directory");
    stand_in(sdk.path(), "makeappx", "exit 0\n");
    std::fs::write(project_dir.path().join("key.pfx"), b"pfx").expect("a certificate");
    let signed = "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n";
    let env = |name: &str| (name == CERTIFICATE_PASSWORD_ENV).then(|| OsString::from("pw"));
    let refused = Plan::try_new(
        declared(&project(project_dir.path(), signed), true, &env),
        &Declarations::default(),
        fresh.path(),
        &search_in(true, sdk.path()),
    );
    assert!(
        matches!(refused, Err(BuildError::Msix(Error::NoSigntool))),
        "{refused:?}"
    );

    assert!(!fresh.path().join("msix").exists());
}

/// On a Windows host `makeappx` is found in the highest Windows SDK that
/// has it for the host, the versions compared as numbers (`10.0.9.0` is
/// below `10.0.22621.0`, though above it as text); an arm64 host takes an
/// arm64 tool and else an x64 one, which it runs emulated. It packs with
/// `/o /d /p`.
#[test]
fn makeappx_is_found_in_the_highest_windows_sdk() {
    let program_files = tempfile::tempdir().expect("a temporary directory");
    let bin = program_files
        .path()
        .join("Windows Kits")
        .join("10")
        .join("bin");
    let install = |version: &str, architecture: &str| {
        let dir = bin.join(version).join(architecture);
        std::fs::create_dir_all(&dir).expect("an SDK directory");
        std::fs::write(dir.join("makeappx.exe"), b"").expect("makeappx");
        dir.join("makeappx.exe")
    };
    install("10.0.9.0", "x64");
    install("10.0.19041.0", "x64");
    let newest_x64 = install("10.0.22621.0", "x64");
    std::fs::create_dir_all(bin.join("x64")).expect("a directory that is no version");
    let empty = tempfile::tempdir().expect("a temporary directory");
    let search = |host_architecture: Architecture| ToolSearch {
        program_files_x86: Some(program_files.path().as_os_str().to_owned()),
        host_architecture,
        ..search_in(true, empty.path())
    };

    assert_eq!(
        Packager::find(&search(Architecture::X64)),
        Some(Packager::MakeAppx(newest_x64.clone()))
    );
    // No SDK has arm64 tools: the x64 ones.
    assert_eq!(
        Packager::find(&search(Architecture::Arm64)),
        Some(Packager::MakeAppx(newest_x64.clone()))
    );
    let arm64 = install("10.0.19041.0", "arm64");
    assert_eq!(
        Packager::find(&search(Architecture::Arm64)),
        Some(Packager::MakeAppx(arm64))
    );
    assert_eq!(
        Packager::find(&search(Architecture::X64)),
        Some(Packager::MakeAppx(newest_x64.clone()))
    );

    let args = Packager::MakeAppx(newest_x64).args(Path::new("layout"), Path::new("app.msix"));
    assert_eq!(args, ["pack", "/o", "/d", "layout", "/p", "app.msix"]);
}

/// Write an executable stand-in for `name` into `dir`, a shell script whose
/// body is `body`.
#[cfg(unix)]
fn stand_in(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;

    let script = dir.join(name);
    std::fs::write(&script, format!("#!/bin/sh\n{body}")).expect("the stand-in");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("an executable stand-in");
    script
}

/// `run` again while its tool was found busy: a process forked by another
/// test while a stand-in was being written holds it open for writing until
/// it execs, so its first run may fail with `ETXTBSY`.
#[cfg(unix)]
fn retrying_busy<T>(mut run: impl FnMut() -> BuildResult<T>) -> BuildResult<T> {
    for _ in 0..5 {
        match run() {
            Err(BuildError::CommandFailed { stderr, .. }) if stderr.contains("busy") => {
                hold_for(std::time::Duration::from_millis(50));
            }
            result => return result,
        }
    }
    run()
}

/// The body of a `makemsix` or `makeappx` stand-in that records its
/// arguments beside itself and writes a package to the path after `flag`.
#[cfg(unix)]
fn packing_body(flag: &str) -> String {
    format!(
        "printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n\
         while [ $# -gt 0 ]; do\n  if [ \"$1\" = {flag} ]; then printf msix > \"$2\"; fi\n  \
         shift\ndone\n"
    )
}

/// On any other host `makemsix` on `PATH` packs the layout, given
/// `pack -d <layout> -p <package>`, and the package lands at
/// `<name>_<version>_<architecture>.msix` beside the layout's directory.
#[cfg(unix)]
#[test]
fn makemsix_on_path_packs_the_layout() {
    let bin = tempfile::tempdir().expect("a temporary directory");
    let script = stand_in(bin.path(), "makemsix", &packing_body("-p"));
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let executable = project_dir.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    let output = tempfile::tempdir().expect("a temporary directory");
    let search = search_in(false, bin.path());
    assert_eq!(Packager::find(&search), Some(Packager::MakeMsix(script)));
    let plan = Plan::try_new(
        declared(&project(project_dir.path(), ""), false, &|_| None),
        &opening_declarations(),
        output.path(),
        &search,
    )
    .expect("a plan");
    let package = retrying_busy(|| plan.package(&executable)).expect("the package");

    let expected = output.path().join("com.example.my-notes_1.4.2.0_x64.msix");
    assert_eq!(package.path, expected);
    assert_eq!(package.size_bytes, 4);
    assert_eq!(package.signing, Signing::TestPackage);
    let args = std::fs::read_to_string(bin.path().join("args")).expect("the arguments");
    let mut lines = args.lines();
    let content = output.path().join("msix").join("layout");
    assert_eq!(
        [lines.next(), lines.next(), lines.next(), lines.next()],
        [
            Some("pack"),
            Some("-d"),
            Some(content.to_str().expect("UTF-8")),
            Some("-p")
        ]
    );
    // Packed under a temporary name in the layout's directory, then moved.
    let packed = PathBuf::from(lines.next().expect("the package's path"));
    assert!(packed.starts_with(output.path().join("msix")), "{args}");
    assert!(!packed.exists());
    assert!(content.join("AppxManifest.xml").is_file());
    let entries: Vec<_> = std::fs::read_dir(output.path().join("msix"))
        .expect("the layout's directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(entries.len(), 2, "the marker and the layout: {entries:?}");

    // A package that names its publisher and no key is left unsigned.
    let published = Plan::try_new(
        declared(
            &project(
                project_dir.path(),
                "[signing.windows]\npublisher = \"CN=Example\"\n",
            ),
            false,
            &|_| None,
        ),
        &Declarations::default(),
        output.path(),
        &search,
    )
    .expect("a plan");
    let package = retrying_busy(|| published.package(&executable)).expect("the package");
    assert_eq!(package.signing, Signing::Unsigned);
}

/// Windows refuses to install a package on a release below the `MinVersion`
/// its manifest states: the floor `[platforms.windows]` asks for, or the
/// first release that installs MSIX packages where that is newer.
#[cfg(unix)]
#[test]
fn a_package_installs_from_the_windows_floor_the_project_asks_for() {
    let bin = tempfile::tempdir().expect("a temporary directory");
    stand_in(bin.path(), "makemsix", &packing_body("-p"));
    for (min, oldest, tested) in [
        ("", 17763, 26100),
        ("[platforms.windows]\nmin = 17134\n", 17763, 26100),
        ("[platforms.windows]\nmin = 22621\n", 22621, 26100),
        ("[platforms.windows]\nmin = 28000\n", 28000, 28000),
    ] {
        let project_dir = tempfile::tempdir().expect("a temporary directory");
        let executable = project_dir.path().join("notes.exe");
        std::fs::write(&executable, b"MZ").expect("the executable");
        let output = tempfile::tempdir().expect("a temporary directory");
        let plan = Plan::try_new(
            declared(&project(project_dir.path(), min), false, &|_| None),
            &Declarations::default(),
            output.path(),
            &search_in(false, bin.path()),
        )
        .expect("a plan");
        retrying_busy(|| plan.package(&executable)).expect("the package");
        let manifest = output.path().join("msix/layout/AppxManifest.xml");
        let manifest = std::fs::read_to_string(manifest).expect("the manifest");
        let states = format!("MinVersion=\"10.0.{oldest}.0\" MaxVersionTested=\"10.0.{tested}.0\"");
        assert!(manifest.contains(&states), "{min}\n{manifest}");
    }
    for (min, refusal) in [(9600, "below FLUI's floor"), (65536, "is above 65535")] {
        let project_dir = tempfile::tempdir().expect("a temporary directory");
        let table = format!("[platforms.windows]\nmin = {min}\n");
        let refused = DeclaredPackage::try_new(
            &project(project_dir.path(), &table),
            Profile::Debug,
            "x86_64-pc-windows-msvc",
            false,
            &|_| None,
        )
        .expect_err("refused before the build")
        .to_string();
        assert!(refused.contains(refusal), "{min}: {refused}");
    }
}

/// An executable whose name is not UTF-8 is refused before anything is
/// staged: the manifest's `Executable` would name another file than the
/// layout holds.
#[cfg(unix)]
#[test]
fn an_executable_name_that_is_not_utf8_is_refused() {
    use std::os::unix::ffi::OsStrExt as _;

    let bin = tempfile::tempdir().expect("a temporary directory");
    stand_in(bin.path(), "makemsix", &packing_body("-p"));
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let executable = project_dir
        .path()
        .join(std::ffi::OsStr::from_bytes(b"notes\xff.exe"));
    std::fs::write(&executable, b"MZ").expect("the executable");
    let output = tempfile::tempdir().expect("a temporary directory");
    let plan = Plan::try_new(
        declared(&project(project_dir.path(), ""), false, &|_| None),
        &Declarations::default(),
        output.path(),
        &search_in(false, bin.path()),
    )
    .expect("a plan");
    let refused = retrying_busy(|| plan.package(&executable));
    assert!(
        matches!(
            &refused,
            Err(BuildError::InvalidConfig { reason, .. }) if reason.contains("not UTF-8")
        ),
        "{refused:?}"
    );
    assert!(!output.path().join("msix").exists());
}

/// The layout's directory moves into place with its marker: a build that
/// stopped before the move leaves a temporary directory beside it, which
/// the next build neither reads nor is blocked by, and a build that
/// finishes leaves none of its own.
#[test]
fn a_leftover_temporary_layout_does_not_block_the_next_build() {
    let project = tempfile::tempdir().expect("a temporary directory");
    let executable = project.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    let logos = read_logos(project.path()).expect("FLUI's logos");
    let output = tempfile::tempdir().expect("a temporary directory");
    let leftover = output.path().join(".flui-msix-leftover");
    std::fs::create_dir(&leftover).expect("a leftover directory");
    let layout = output.path().join("msix");

    for _ in 0..2 {
        let content = stage(&layout, &executable, &[], "<Package/>", &logos).expect("the layout");
        assert!(layout.join(LAYOUT_MARKER).is_file());
        assert!(content.join("notes.exe").is_file());
    }
    let mut entries: Vec<_> = std::fs::read_dir(output.path())
        .expect("the output")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    entries.sort();
    assert_eq!(entries, [".flui-msix-leftover", "msix"]);
}

/// A packager or a signer that fails leaves no file at the package's name
/// but the one an earlier build put there, and nothing of its own.
#[cfg(unix)]
#[test]
fn a_failed_tool_keeps_the_earlier_package() {
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let executable = project_dir.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    std::fs::write(project_dir.path().join("key.pfx"), b"pfx").expect("a certificate");
    let signed = "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n";
    let env = |name: &str| (name == CERTIFICATE_PASSWORD_ENV).then(|| OsString::from("pw"));

    // A packager that writes half a package and fails; a packager that
    // succeeds and a signer that fails.
    let failing_packager = tempfile::tempdir().expect("a temporary directory");
    stand_in(
        failing_packager.path(),
        "makemsix",
        "while [ $# -gt 0 ]; do\n  if [ \"$1\" = -p ]; then printf half > \"$2\"; fi\n  \
         shift\ndone\necho 'pack failed' >&2\nexit 3\n",
    );
    let failing_signer = tempfile::tempdir().expect("a temporary directory");
    stand_in(failing_signer.path(), "makeappx", &packing_body("/p"));
    stand_in(
        failing_signer.path(),
        "signtool",
        "echo 'sign failed' >&2\nexit 1\n",
    );
    for (bin, windows, extra) in [
        (failing_packager.path(), false, ""),
        (failing_signer.path(), true, signed),
    ] {
        let output = tempfile::tempdir().expect("a temporary directory");
        let final_name = output.path().join("com.example.my-notes_1.4.2.0_x64.msix");
        std::fs::write(&final_name, b"older").expect("an earlier package");
        let plan = Plan::try_new(
            declared(&project(project_dir.path(), extra), windows, &env),
            &Declarations::default(),
            output.path(),
            &search_in(windows, bin),
        )
        .expect("a plan");
        let failed = retrying_busy(|| plan.package(&executable));
        assert!(
            matches!(&failed, Err(BuildError::CommandFailed { stderr, .. }) if stderr.contains("failed")),
            "{failed:?}"
        );
        assert_eq!(
            std::fs::read(&final_name).expect("the earlier package"),
            b"older"
        );
        let mut left: Vec<_> = std::fs::read_dir(output.path().join("msix"))
            .expect("the layout's directory")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        left.sort();
        assert_eq!(left, [LAYOUT_MARKER, "layout"], "windows: {windows}");
    }
}

/// A package `signtool` signed is reported signed, and moved over the
/// final name like an unsigned one.
#[cfg(unix)]
#[test]
fn a_package_signtool_signed_is_reported_signed() {
    let bin = tempfile::tempdir().expect("a temporary directory");
    stand_in(bin.path(), "makeappx", &packing_body("/p"));
    stand_in(bin.path(), "signtool", "exit 0\n");
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let executable = project_dir.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    std::fs::write(project_dir.path().join("key.pfx"), b"pfx").expect("a certificate");
    let signed = "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n";
    let env = |name: &str| (name == CERTIFICATE_PASSWORD_ENV).then(|| OsString::from("pw"));
    let output = tempfile::tempdir().expect("a temporary directory");
    let plan = Plan::try_new(
        declared(&project(project_dir.path(), signed), true, &env),
        &Declarations::default(),
        output.path(),
        &search_in(true, bin.path()),
    )
    .expect("a plan");
    let package = retrying_busy(|| plan.package(&executable)).expect("the package");
    assert_eq!(package.signing, Signing::Signed);
    assert_eq!(
        package.path,
        output.path().join("com.example.my-notes_1.4.2.0_x64.msix")
    );
    assert!(package.path.is_file());
}

/// A packager that exits with success but writes no package is a failure
/// of its own, naming where the package was to be.
#[cfg(unix)]
#[test]
fn a_packager_that_writes_nothing_is_refused() {
    let bin = tempfile::tempdir().expect("a temporary directory");
    stand_in(bin.path(), "makemsix", "exit 0\n");
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let executable = project_dir.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    let output = tempfile::tempdir().expect("a temporary directory");
    let plan = Plan::try_new(
        declared(&project(project_dir.path(), ""), false, &|_| None),
        &Declarations::default(),
        output.path(),
        &search_in(false, bin.path()),
    )
    .expect("a plan");
    let failed = retrying_busy(|| plan.package(&executable));
    assert!(
        matches!(
            &failed,
            Err(BuildError::CommandFailed { exit_code: 0, stderr, .. })
                if stderr.contains("wrote no package")
        ),
        "{failed:?}"
    );
    assert!(
        !output
            .path()
            .join("com.example.my-notes_1.4.2.0_x64.msix")
            .exists()
    );
}

/// `signtool` is given `sign /fd SHA256`, the time-stamp server when one is
/// named (`/tr <url> /td SHA256`), the key (`/f <pfx> /p <password>` or
/// `/sha1 <thumbprint>`) and the package; the command a message shows, and
/// what a failing `signtool` printed on stderr or stdout, never hold the
/// password, however often it was echoed.
#[cfg(unix)]
#[test]
fn signtool_is_given_the_key_and_the_time_stamp() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    std::fs::write(dir.path().join("key.pfx"), b"pfx").expect("a certificate");
    let password = "s3cret-pw";
    let env = |name: &str| (name == CERTIFICATE_PASSWORD_ENV).then(|| OsString::from(password));
    let signer = |table: &str| {
        let signing = toml::from_str::<FluiConfig>(&config(table))
            .expect("a flui.toml")
            .signing
            .windows;
        Signer::resolve(signing.as_ref(), dir.path(), true, &env)
            .expect("a signer")
            .expect("a key")
    };
    let thumbprint = "0123456789abcdef0123456789ABCDEF01234567";
    let pfx = dir.path().join("key.pfx");
    let package = dir.path().join("app.msix");
    let recording = stand_in(
        dir.path(),
        "signtool",
        "printf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n",
    );
    for (table, expected) in [
        (
            "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n".to_owned(),
            vec![
                "sign",
                "/fd",
                "SHA256",
                "/f",
                pfx.to_str().expect("UTF-8"),
                "/p",
                password,
                package.to_str().expect("UTF-8"),
            ],
        ),
        (
            format!(
                "[signing.windows]\npublisher = \"CN=Example\"\nthumbprint = \"{thumbprint}\"\n\
                 timestamp_url = \"http://timestamp.example.com\"\n"
            ),
            vec![
                "sign",
                "/fd",
                "SHA256",
                "/tr",
                "http://timestamp.example.com",
                "/td",
                "SHA256",
                "/sha1",
                thumbprint,
                package.to_str().expect("UTF-8"),
            ],
        ),
    ] {
        retrying_busy(|| super::tools::sign(&recording, &signer(&table), &package))
            .expect("signed");
        let args = std::fs::read_to_string(dir.path().join("args")).expect("the arguments");
        assert_eq!(args.lines().collect::<Vec<_>>(), expected);
    }

    let echoing = stand_in(
        dir.path(),
        "signtool-failing",
        "echo \"refused: $*\" >&2\nexit 1\n",
    );
    let failed = retrying_busy(|| {
        super::tools::sign(
            &echoing,
            &signer("[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n"),
            &package,
        )
    });
    let Err(BuildError::CommandFailed {
        command, stderr, ..
    }) = failed
    else {
        panic!("signtool failed: {failed:?}");
    };
    assert!(stderr.contains("refused: sign"), "{stderr}");
    assert!(
        !command.contains(password) && !stderr.contains(password),
        "{command}\n{stderr}"
    );
    assert!(command.contains(&format!("/p %{CERTIFICATE_PASSWORD_ENV}%")));

    // A tool that echoes the password twice on stdout has both cut.
    let echoing_twice = stand_in(
        dir.path(),
        "signtool-echoing",
        "echo \"refused: $* and again $*\"\nexit 1\n",
    );
    let failed = retrying_busy(|| {
        super::tools::sign(
            &echoing_twice,
            &signer("[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n"),
            &package,
        )
    });
    let Err(BuildError::CommandFailed { stderr, .. }) = failed else {
        panic!("signtool failed: {failed:?}");
    };
    assert!(!stderr.contains(password), "{stderr}");
    assert_eq!(stderr.matches("<password>").count(), 2, "{stderr}");
}

/// A key is used only with the publisher it was issued to, on a Windows
/// host; a certificate as a file with its password in the environment, or
/// a thumbprint of 40 hex digits, never both; a time-stamp server only with
/// a key. Without a key, nothing is signed.
#[test]
fn the_signing_key_is_decided_before_the_build() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    std::fs::write(dir.path().join("key.pfx"), b"pfx").expect("a certificate");
    let parse = |table: &str| {
        toml::from_str::<FluiConfig>(&config(table))
            .expect("a flui.toml")
            .signing
            .windows
    };
    let password = |name: &str| (name == CERTIFICATE_PASSWORD_ENV).then(|| OsString::from("pw"));
    let empty_password = |name: &str| (name == CERTIFICATE_PASSWORD_ENV).then(OsString::new);
    let none = |_: &str| None;
    let resolve = |table: &str, windows: bool, env: &dyn Fn(&str) -> Option<OsString>| {
        Signer::resolve(parse(table).as_ref(), dir.path(), windows, env)
    };
    const PFX: &str = "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n";
    const STORE: &str = "[signing.windows]\npublisher = \"CN=Example\"\n\
                         thumbprint = \"0123456789abcdef0123456789abcdef01234567\"\n";

    assert_eq!(
        resolve(
            "[signing.windows]\npublisher = \"CN=Example\"\n",
            true,
            &password
        ),
        Ok(None)
    );
    assert_eq!(Signer::resolve(None, dir.path(), true, &password), Ok(None));
    for (table, refusal) in [
        (
            "[signing.windows]\ncertificate = \"key.pfx\"\n",
            Error::CertificateWithoutPublisher,
        ),
        (
            "[signing.windows]\nthumbprint = \"0123456789abcdef0123456789abcdef01234567\"\n",
            Error::CertificateWithoutPublisher,
        ),
        (
            "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n\
             thumbprint = \"0123456789abcdef0123456789abcdef01234567\"\n",
            Error::CertificateAndThumbprint,
        ),
        (
            "[signing.windows]\npublisher = \"CN=Example\"\n\
             timestamp_url = \"http://timestamp.example.com\"\n",
            Error::TimestampWithoutKey,
        ),
    ] {
        assert_eq!(resolve(table, true, &password), Err(refusal), "{table}");
    }
    for table in [PFX, STORE] {
        assert_eq!(
            resolve(table, false, &password),
            Err(Error::SigningNeedsWindows)
        );
    }
    assert_eq!(resolve(PFX, true, &none), Err(Error::PasswordUnset));
    assert_eq!(
        resolve(PFX, true, &empty_password),
        Err(Error::PasswordUnset)
    );
    let from_file = resolve(PFX, true, &password)
        .expect("a signer")
        .expect("a key");
    assert!(matches!(
        &from_file.key,
        SigningKey::File { certificate, .. } if *certificate == dir.path().join("key.pfx")
    ));
    assert!(!format!("{from_file:?}").contains("\"pw\""));
    let from_store = resolve(STORE, true, &none)
        .expect("a signer")
        .expect("a key");
    assert_eq!(
        from_store.key,
        SigningKey::Store(
            Thumbprint::try_new("0123456789abcdef0123456789abcdef01234567").expect("a thumbprint")
        )
    );
    assert_eq!(
        resolve(
            "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"gone.pfx\"\n",
            true,
            &password
        ),
        Err(Error::CertificateMissing {
            certificate: dir.path().join("gone.pfx")
        })
    );

    // A thumbprint or a time-stamp server `flui.toml` holds is checked when
    // the file loads.
    for table in [
        "[signing.windows]\nthumbprint = \"0123\"\n",
        "[signing.windows]\nthumbprint = \"0123456789abcdef0123456789abcdef0123456g\"\n",
        "[signing.windows]\ntimestamp_url = \"ftp://timestamp.example.com\"\n",
        "[signing.windows]\ntimestamp_url = \"http:// spaced\"\n",
    ] {
        assert!(
            toml::from_str::<FluiConfig>(&config(table)).is_err(),
            "{table}"
        );
    }

    // The refusal reaches the declared package, before anything compiles.
    let refused = DeclaredPackage::try_new(
        &project(dir.path(), PFX),
        Profile::Debug,
        "x86_64-pc-windows-msvc",
        false,
        &password,
    );
    assert!(
        matches!(refused, Err(Error::SigningNeedsWindows)),
        "{refused:?}"
    );
}
