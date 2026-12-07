use std::ffi::OsString;
use std::path::{Path, PathBuf};

use super::{
    Architecture, Identity, Logo, LogoSource, ManifestFacts, MsixError, MsixPlan, Packager,
    Publisher, ToolSearch, appx_manifest, identity_name, package_version, signing_certificate,
    stage,
};
use crate::build::assets::PackagedAsset;
use crate::build::error::BuildError;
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
        [1, 4, 2],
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
        declarations,
    })
    .expect("a manifest")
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
    let layout = tempfile::tempdir().expect("a temporary directory");
    let project = tempfile::tempdir().expect("a temporary directory");
    let executable = project.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    stage(layout.path(), &executable, &[], &text, project.path()).expect("the layout");
    let logos: Vec<&str> = document
        .descendants()
        .filter(|node| node.has_tag_name((FOUNDATION, "Logo")))
        .filter_map(|node| node.text())
        .chain([
            attribute(visual, "Square150x150Logo"),
            attribute(visual, "Square44x44Logo"),
        ])
        .collect();
    assert_eq!(logos.len(), 3);
    for logo in logos {
        let path: PathBuf = logo.split('\\').collect();
        assert!(layout.path().join(&path).is_file(), "{logo}");
    }
}

/// An id, a version or a publisher MSIX refuses is refused with the rule it
/// breaks; a test package's publisher carries the organization ID of an
/// unsigned package.
#[test]
fn an_identity_msix_refuses_is_refused() {
    assert_eq!(
        identity_name("com.example.my_notes").as_deref(),
        Ok("com.example.my-notes")
    );
    for id in [
        "com.example.nötes",
        "com.example notes",
        "a.",
        "com.example.a_very_long_application_name_beyond_fifty",
    ] {
        assert!(
            matches!(identity_name(id), Err(MsixError::IdentityName { .. })),
            "{id}"
        );
    }

    assert_eq!(package_version([1, 4, 2]).as_deref(), Ok("1.4.2.0"));
    assert_eq!(
        package_version([65_535, 0, 0]).as_deref(),
        Ok("65535.0.0.0")
    );
    for (version, part) in [
        ([65_536, 0, 0], "major"),
        ([1, 65_536, 0], "minor"),
        ([1, 0, 65_536], "patch"),
    ] {
        assert!(
            matches!(
                package_version(version),
                Err(MsixError::VersionPart { part: refused, value: 65_536, .. }) if refused == part
            ),
            "{version:?}"
        );
    }

    for (publisher, accepted) in [
        ("CN=Example", true),
        (
            "CN=Example Corp, O=Example Corp, L=Redmond, S=Washington, C=US",
            true,
        ),
        ("CN=\"Example, Inc.\", C=US", true),
        ("CN=Example, OID.1.3.6.1.4.1.311=1", true),
        ("O=Example Corp, CN=Example", false),
        ("Example Corp", false),
        ("CN=", false),
        ("CN=a,O=b", false),
        ("CN=a; O=b", false),
        ("CN=a, XX=b", false),
        ("CN=a, OID.1=3", false),
        ("CN=a, OID.1.02=3", false),
        ("CN=\"unclosed", false),
        ("CN=a\u{1}b", false),
    ] {
        assert_eq!(
            Publisher::try_new(publisher).is_ok(),
            accepted,
            "{publisher:?}"
        );
    }
    assert_eq!(
        Publisher::try_new("CN=\"Example, Inc.\", C=US")
            .expect("a publisher")
            .common_name(),
        "Example, Inc."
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

    // A publisher `flui.toml` holds is checked when the file loads.
    let refused = toml::from_str::<FluiConfig>(&config("[signing.windows]\npublisher = \"O=x\"\n"));
    assert!(
        refused
            .as_ref()
            .is_err_and(|error| error.to_string().contains("CN=")),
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
        Err(MsixError::Architecture { .. })
    ));
}

/// Bytes that start with the PNG signature, all a project logo is checked for.
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nproject logo";

/// The layout holds the executable, the manifest, the three logos (FLUI's,
/// or the project's where it has one) and the assets; a project logo that is
/// not a PNG is refused before an earlier layout is touched, and a new
/// layout replaces what an earlier one held.
#[test]
fn the_layout_holds_the_package() {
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
    let output = tempfile::tempdir().expect("a temporary directory");
    let layout = output.path().join("msix");

    let logos =
        stage(&layout, &executable, &assets, "<Package/>", project.path()).expect("the layout");
    assert_eq!(
        logos,
        Logo::ALL.map(|logo| (logo, LogoSource::Default)).to_vec()
    );
    assert_eq!(
        std::fs::read(layout.join("notes.exe")).expect("the executable"),
        b"MZ"
    );
    assert_eq!(
        std::fs::read_to_string(layout.join("AppxManifest.xml")).expect("the manifest"),
        "<Package/>"
    );
    for logo in Logo::ALL {
        let bytes = std::fs::read(layout.join("Assets").join(logo.file_name())).expect("a logo");
        assert_eq!(bytes, logo.default_png(), "{}", logo.file_name());
        assert!(bytes.starts_with(&super::PNG_SIGNATURE));
        assert!(bytes.len() < 4096, "{}", logo.file_name());
    }
    assert_eq!(
        std::fs::read(layout.join("flui_assets").join("assets").join("logo.txt"))
            .expect("the asset"),
        b"asset"
    );

    // The project's own logo replaces FLUI's, and an earlier layout's files
    // go.
    std::fs::write(layout.join("stale.txt"), b"stale").expect("a stale file");
    let own = super::project_logo_dir(project.path());
    std::fs::create_dir_all(&own).expect("the logo directory");
    std::fs::write(own.join("Square44x44Logo.png"), PNG).expect("a logo");
    let logos = stage(&layout, &executable, &[], "<Package/>", project.path()).expect("the layout");
    assert_eq!(
        logos,
        [
            (Logo::Store, LogoSource::Default),
            (Logo::Square150, LogoSource::Default),
            (Logo::Square44, LogoSource::Project),
        ]
    );
    assert_eq!(
        std::fs::read(layout.join("Assets").join("Square44x44Logo.png")).expect("the logo"),
        PNG
    );
    assert!(!layout.join("stale.txt").exists());
    assert!(!layout.join("flui_assets").exists());

    std::fs::write(own.join("StoreLogo.png"), b"GIF89a").expect("a logo");
    let refused = stage(&layout, &executable, &[], "<Other/>", project.path());
    assert!(
        matches!(refused, Err(BuildError::Msix(MsixError::Logo { .. }))),
        "{refused:?}"
    );
    assert_eq!(
        std::fs::read_to_string(layout.join("AppxManifest.xml")).expect("the manifest"),
        "<Package/>",
        "a refused logo leaves the earlier layout"
    );
}

/// The `flui.toml` of the notes application, with `extra` appended.
fn config(extra: &str) -> String {
    format!(
        "[app]\nname = \"notes\"\nversion = \"1.4.2\"\nid = \"com.example.my_notes\"\n\
         [build]\ntarget_platforms = [\"windows\"]\n{extra}"
    )
}

fn project(dir: &Path, extra: &str) -> Project {
    Project {
        config: toml::from_str(&config(extra)).expect("a flui.toml"),
        dir: dir.to_path_buf(),
    }
}

/// A search that finds nothing: an empty `PATH` and no SDK.
fn empty_search(windows: bool, path: &Path) -> ToolSearch {
    ToolSearch {
        windows,
        path: Some(path.as_os_str().to_owned()),
        program_files_x86: None,
        host_architecture: "x64",
    }
}

/// With no packager the build fails naming both tools, and the staged
/// layout stays, its manifest readable.
#[test]
fn without_a_packager_the_layout_stays() {
    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let plan = MsixPlan::try_new(
        &project(project_dir.path(), ""),
        "x86_64-pc-windows-msvc",
        false,
        &|_| None,
    )
    .expect("a plan");
    let executable = project_dir.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    let empty = tempfile::tempdir().expect("a temporary directory");
    let output = tempfile::tempdir().expect("a temporary directory");
    for windows in [false, true] {
        assert_eq!(Packager::find(&empty_search(windows, empty.path())), None);
        let refused = plan.package(
            &executable,
            &Declarations::default(),
            output.path(),
            &empty_search(windows, empty.path()),
        );
        let Err(BuildError::Msix(error @ MsixError::NoPackager { .. })) = refused else {
            panic!("no packager: {refused:?}");
        };
        let message = error.to_string();
        assert!(
            message.contains("makeappx") && message.contains("makemsix"),
            "{message}"
        );
    }
    let manifest = std::fs::read_to_string(output.path().join("msix").join("AppxManifest.xml"))
        .expect("the manifest stays");
    roxmltree::Document::parse(&manifest).expect("the manifest is XML");
}

/// On a Windows host `makeappx` is found in the highest Windows SDK of the
/// host's architecture when it is not on `PATH`, and packs with `/o /d /p`.
#[test]
fn makeappx_is_found_in_the_highest_windows_sdk() {
    let program_files = tempfile::tempdir().expect("a temporary directory");
    let bin = program_files
        .path()
        .join("Windows Kits")
        .join("10")
        .join("bin");
    for (version, architecture) in [
        ("10.0.19041.0", "x64"),
        ("10.0.22621.0", "x64"),
        ("10.0.26100.0", "arm64"),
    ] {
        let dir = bin.join(version).join(architecture);
        std::fs::create_dir_all(&dir).expect("an SDK directory");
        std::fs::write(dir.join("makeappx.exe"), b"").expect("makeappx");
    }
    std::fs::create_dir_all(bin.join("x64")).expect("a directory that is no version");
    let empty = tempfile::tempdir().expect("a temporary directory");
    let mut search = empty_search(true, empty.path());
    search.program_files_x86 = Some(program_files.path().as_os_str().to_owned());
    let found = Packager::find(&search);
    let expected = bin.join("10.0.22621.0").join("x64").join("makeappx.exe");
    assert_eq!(found, Some(Packager::MakeAppx(expected.clone())));
    let args = Packager::MakeAppx(expected).args(Path::new("layout"), Path::new("app.msix"));
    assert_eq!(args, ["pack", "/o", "/d", "layout", "/p", "app.msix"]);
}

/// On any other host `makemsix` on `PATH` packs the layout into
/// `<name>_<version>_<architecture>.msix` beside it, given `pack -d <layout>
/// -p <package>`.
#[cfg(unix)]
#[test]
fn makemsix_on_path_packs_the_layout() {
    use std::os::unix::fs::PermissionsExt;

    let bin = tempfile::tempdir().expect("a temporary directory");
    let script = bin.path().join("makemsix");
    // Records its arguments beside itself and writes the file after `-p`.
    std::fs::write(
        &script,
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$(dirname \"$0\")/args\"\n\
         while [ $# -gt 0 ]; do\n  if [ \"$1\" = -p ]; then printf msix > \"$2\"; fi\n  \
         shift\ndone\n",
    )
    .expect("the stand-in");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("an executable stand-in");

    let project_dir = tempfile::tempdir().expect("a temporary directory");
    let executable = project_dir.path().join("notes.exe");
    std::fs::write(&executable, b"MZ").expect("the executable");
    let plan = MsixPlan::try_new(
        &project(project_dir.path(), ""),
        "aarch64-pc-windows-msvc",
        false,
        &|_| None,
    )
    .expect("a plan");
    let output = tempfile::tempdir().expect("a temporary directory");
    let search = empty_search(false, bin.path());
    assert_eq!(
        Packager::find(&search),
        Some(Packager::MakeMsix(script))
    );
    // A process forked by another test while the stand-in was being written
    // holds it open for writing until it execs, so its first run may find it
    // busy (ETXTBSY).
    let mut attempts = 0;
    let package = loop {
        match plan.package(&executable, &opening_declarations(), output.path(), &search) {
            Err(BuildError::CommandFailed { stderr, .. })
                if attempts < 5 && stderr.contains("busy") =>
            {
                attempts += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            result => break result.expect("the package"),
        }
    };
    let expected = output
        .path()
        .join("com.example.my-notes_1.4.2.0_arm64.msix");
    assert_eq!(package.path, expected);
    assert_eq!(package.size_bytes, 4);
    assert!(!package.signed);
    let args = std::fs::read_to_string(bin.path().join("args")).expect("the arguments");
    let layout = output.path().join("msix");
    assert_eq!(
        args,
        format!(
            "pack\n-d\n{}\n-p\n{}\n",
            layout.display(),
            expected.display()
        )
    );
    assert!(layout.join("AppxManifest.xml").is_file());
}

/// A certificate is used only with the publisher it was issued to, on a
/// Windows host, as a file, with its password in the environment; without
/// one, nothing is signed.
#[test]
fn the_certificate_is_decided_before_the_build() {
    let dir = tempfile::tempdir().expect("a temporary directory");
    std::fs::write(dir.path().join("key.pfx"), b"pfx").expect("a certificate");
    let parse = |table: &str| {
        toml::from_str::<FluiConfig>(&config(table))
            .expect("a flui.toml")
            .signing
            .windows
    };
    let password =
        |name: &str| (name == super::CERTIFICATE_PASSWORD_ENV).then(|| OsString::from("pw"));
    let empty_password = |name: &str| (name == super::CERTIFICATE_PASSWORD_ENV).then(OsString::new);
    let none = |_: &str| None;

    let publisher_only = parse("[signing.windows]\npublisher = \"CN=Example\"\n");
    assert_eq!(
        signing_certificate(publisher_only.as_ref(), dir.path(), true, &password),
        Ok(None)
    );
    assert_eq!(
        signing_certificate(None, dir.path(), true, &password),
        Ok(None)
    );

    let without_publisher = parse("[signing.windows]\ncertificate = \"key.pfx\"\n");
    assert_eq!(
        signing_certificate(without_publisher.as_ref(), dir.path(), true, &password),
        Err(MsixError::CertificateWithoutPublisher)
    );

    let signed =
        parse("[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n");
    assert_eq!(
        signing_certificate(signed.as_ref(), dir.path(), false, &password),
        Err(MsixError::SigningNeedsWindows)
    );
    assert_eq!(
        signing_certificate(signed.as_ref(), dir.path(), true, &none),
        Err(MsixError::PasswordUnset)
    );
    assert_eq!(
        signing_certificate(signed.as_ref(), dir.path(), true, &empty_password),
        Err(MsixError::PasswordUnset)
    );
    assert_eq!(
        signing_certificate(signed.as_ref(), dir.path(), true, &password),
        Ok(Some(dir.path().join("key.pfx")))
    );

    let missing =
        parse("[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"gone.pfx\"\n");
    assert_eq!(
        signing_certificate(missing.as_ref(), dir.path(), true, &password),
        Err(MsixError::CertificateMissing {
            certificate: dir.path().join("gone.pfx")
        })
    );

    // The refusal reaches the plan, before anything compiles.
    let refused = MsixPlan::try_new(
        &project(
            dir.path(),
            "[signing.windows]\npublisher = \"CN=Example\"\ncertificate = \"key.pfx\"\n",
        ),
        "x86_64-pc-windows-msvc",
        false,
        &password,
    );
    assert!(
        matches!(refused, Err(MsixError::SigningNeedsWindows)),
        "{refused:?}"
    );
}
