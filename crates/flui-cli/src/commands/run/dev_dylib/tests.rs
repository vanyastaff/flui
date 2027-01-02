use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cargo_metadata::{Metadata, Package, PackageId};

use super::{Builds, DevDylibError, Plan, Source, units};
use crate::build::toolchain::cargo_messages::BuiltLibrary;
use crate::build::toolchain::environment::rust_host_triple;

/// A project on disk: an application whose library depends on a workspace member, on a crate
/// outside the workspace with a feature, and on a procedural macro, with a development
/// dependency that turns on another feature, and a stand-in facade beside it, whose launch runs
/// for a minute as an application would, that holds the
/// reload package, which depends on `reload_dep` when given (a dependency spec of `dep`).
pub(in crate::commands::run) struct Fixture {
    _dir: tempfile::TempDir,
    pub(in crate::commands::run) root: PathBuf,
}

impl Fixture {
    pub(in crate::commands::run) fn new(reload_dep: Option<&str>) -> Self {
        let dir = tempfile::TempDir::new().expect("a temporary directory");
        let root = dir.path().to_path_buf();
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("a file has a directory"))
                .expect("create the fixture's directories");
            std::fs::write(path, text).expect("write a fixture file");
        };
        write(
            "app/Cargo.toml",
            "[workspace]\nmembers = [\".\", \"member\"]\n\n\
             [package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [dependencies]\nflui = { path = \"../flui\", features = [\"fx\"] }\nmember = { path = \"member\" }\n\
             dep = { path = \"../dep\", features = [\"extra\"] }\nmac = { path = \"../mac\" }\n\n\
             [dev-dependencies]\ndep = { path = \"../dep\", features = [\"dev-only\"] }\n\n\
             [build-dependencies]\ndep = { path = \"../dep\", features = [\"build-only\"] }\n\n\
             [profile.dev.package.\"*\"]\nopt-level = 1\n",
        );
        write(
            "app/src/lib.rs",
            "pub fn run() -> u32 { dep::value() + member::value() }\n\n\
             // What `#[flui::main]` writes in an image build (ADR-0394 §1).\n\
             #[cfg(flui_dev_image)]\nextern crate flui_dev_dylib as _;\n\
             #[unsafe(no_mangle)]\npub extern \"Rust\" fn flui_image_entry() -> u32 {\n\
             dep::HITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + run()\n}\n",
        );
        write(
            "app/member/Cargo.toml",
            "[package]\nname = \"member\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [dependencies]\nleaf = { path = \"../../leaf\" }\n",
        );
        write(
            "app/member/src/lib.rs",
            "pub fn value() -> u32 { leaf::VALUE }\n",
        );
        write(
            "dep/Cargo.toml",
            "[package]\nname = \"dep\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [features]\nextra = []\ndev-only = []\nbuild-only = []\nmore = []\n",
        );
        write(
            "dep/src/lib.rs",
            "pub fn value() -> u32 { 1 }\n\
             pub static HITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);\n",
        );
        write(
            "leaf/Cargo.toml",
            "[package]\nname = \"leaf\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [lints.rust]\nunexpected_cfgs = { level = \"warn\", check-cfg = \
             [\"cfg(flui_dev_reload)\", \"cfg(fixture_author)\"] }\n",
        );
        // Built only with the reload `cfg` after the author's own rustflags.
        write(
            "leaf/src/lib.rs",
            "#[cfg(not(all(flui_dev_reload, fixture_author)))]\n\
             compile_error!(\"built without the reload cfg or the author's rustflags\");\n\
             pub const VALUE: u32 = 2;\n",
        );
        write("app/build.rs", "fn main() { dep::value(); }\n");
        write(
            "app/.cargo/config.toml",
            "[build]\nrustflags = [\"--cfg\", \"fixture_author\"]\n",
        );
        write(
            "mac/Cargo.toml",
            "[package]\nname = \"mac\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [lib]\nproc-macro = true\n",
        );
        write("mac/src/lib.rs", "");
        write(
            "flui/Cargo.toml",
            "[package]\nname = \"flui\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\n[features]\nfx = []\n",
        );
        write(
            "flui/src/lib.rs",
            "pub mod app { pub mod __entry {\n\
             pub fn launch<H>(_hook: H) -> Result<(), ()> {\n\
             std::thread::sleep(std::time::Duration::from_secs(60)); Ok(())\n}\n} }\n",
        );
        let reload_deps = reload_dep.map_or_else(String::new, |spec| format!("dep = {spec}\n"));
        write(
            "flui/crates/flui-hot-reload/Cargo.toml",
            &format!(
                "[package]\nname = \"flui-hot-reload\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\n\
                 [features]\nhost-hook = []\n\n[dependencies]\n{reload_deps}"
            ),
        );
        write(
            "flui/crates/flui-hot-reload/src/lib.rs",
            "pub struct ImageReloadHook;\n\
             impl ImageReloadHook {\n\
             pub fn new(_manifest: impl Into<std::path::PathBuf>) -> Self { Self }\n}\n",
        );
        Self { _dir: dir, root }
    }

    pub(in crate::commands::run) fn app(&self) -> PathBuf {
        self.root.join("app")
    }

    pub(in crate::commands::run) fn metadata(&self) -> Metadata {
        cargo_metadata::MetadataCommand::new()
            .current_dir(self.app())
            .other_options(vec!["--offline".to_owned()])
            .exec()
            .expect("cargo metadata of the fixture")
    }
}

pub(in crate::commands::run) fn id(metadata: &Metadata, name: &str) -> PackageId {
    metadata
        .packages
        .iter()
        .find(|package| package.name.as_str() == name)
        .unwrap_or_else(|| panic!("the fixture has `{name}`"))
        .id
        .clone()
}

/// The library's own crate and the workspace member it depends on by path reload; every normal
/// dependency of theirs outside the workspace is held, the member's included, and a procedural
/// macro is not; the reload package is the one beside the facade.
#[test]
fn the_dylib_holds_every_dependency_of_the_reloadable_crates() {
    let fixture = Fixture::new(None);
    let metadata = fixture.metadata();
    let plan = Plan::of(&metadata, &id(&metadata, "app")).expect("a plan");
    assert_eq!(
        plan.reloadable,
        BTreeSet::from([id(&metadata, "app"), id(&metadata, "member")])
    );
    let held: Vec<&str> = plan
        .dylib_dependencies
        .iter()
        .map(|held| held.key.as_str())
        .collect();
    assert_eq!(held, ["dep", "flui", "leaf"]);
    assert_eq!(
        plan.reload,
        Source::Path(fixture.root.join("flui/crates/flui-hot-reload"))
    );
}

/// The development dylib the tool builds for the fixture's application.
fn dev_dylib(fixture: &Fixture, plan: &Plan) -> Result<super::DevDylib, DevDylibError> {
    builds(fixture, |builds| builds.dev_dylib(plan))
}

/// `build` run with the fixture's builds for the host, which count no exports.
fn builds<T>(fixture: &Fixture, build: impl FnOnce(&Builds<'_>) -> T) -> T {
    builds_with(fixture, None, build)
}

/// [`builds`] that count the dylib's exports against `export_budget`.
fn builds_with<T>(
    fixture: &Fixture,
    export_budget: Option<usize>,
    build: impl FnOnce(&Builds<'_>) -> T,
) -> T {
    let app = fixture.app();
    let host = rust_host_triple(&app).expect("the host");
    build(&Builds {
        workspace_root: &app,
        library_manifest: &app.join("Cargo.toml"),
        target_directory: &app.join("target"),
        host: &host,
        profile: None,
        features: &[],
        env: &[],
        export_budget,
        recorder: None,
    })
}

/// The dylib and its launcher build, each held dependency with the features the application's
/// library was built with (not a development dependency's), and the units of both builds agree.
#[test]
fn the_dylib_is_built_with_the_features_of_the_applications_build() {
    let fixture = Fixture::new(None);
    let metadata = fixture.metadata();
    let plan = Plan::of(&metadata, &id(&metadata, "app")).expect("a plan");
    let built =
        dev_dylib(&fixture, &plan).expect("the dylib builds and shares the application's units");
    let target = fixture.app().join("target");
    assert!(built.dylib.is_file(), "{}", built.dylib.display());
    assert!(
        built
            .dylib
            .to_string_lossy()
            .ends_with(std::env::consts::DLL_SUFFIX)
    );
    assert!(
        built.launcher.path.is_file(),
        "{}",
        built.launcher.path.display()
    );
    let dylib_manifest: toml::Table =
        std::fs::read_to_string(target.join("flui-dev/workspace/dylib/Cargo.toml"))
            .expect("the dylib's manifest")
            .parse()
            .expect("TOML");
    assert_eq!(
        dylib_manifest["dependencies"]["dep"]["features"],
        toml::Value::Array(vec!["extra".into()])
    );
    let workspace: toml::Table =
        std::fs::read_to_string(target.join("flui-dev/workspace/Cargo.toml"))
            .expect("the workspace's manifest")
            .parse()
            .expect("TOML");
    assert_eq!(
        workspace["profile"]["dev"]["package"]["*"]["opt-level"],
        toml::Value::Integer(1),
        "the application's profiles"
    );
    // A second build leaves the lock file cargo completed with the generated packages alone.
    let lock = target.join("flui-dev/workspace/Cargo.lock");
    let written = std::fs::metadata(&lock)
        .and_then(|lock| lock.modified())
        .expect("the workspace's lock file");
    // It is compiled with the languages `flui.toml` lists by then.
    std::fs::write(
        fixture.app().join("flui.toml"),
        "[app]\nname = \"app\"\nversion = \"0.1.0\"\nid = \"com.example.app\"\n\
         languages = [\"en\", \"ar\"]\n",
    )
    .expect("the project's file");
    dev_dylib(&fixture, &plan).expect("the dylib builds again");
    let config: toml::Table = std::fs::read_to_string(fixture.app().join(".cargo/config.toml"))
        .expect("the cargo configuration")
        .parse()
        .expect("TOML");
    assert!(
        config["env"]["FLUI_APP_LANGUAGES"]
            .to_string()
            .contains("en,ar"),
        "{config}"
    );
    assert_eq!(
        std::fs::metadata(&lock)
            .and_then(|lock| lock.modified())
            .expect("the workspace's lock file"),
        written,
        "a second build copies the application's lock over cargo's"
    );
}

/// ADR-0394 §1: the image is a `cdylib` of the reloadable crates that exports the entry
/// `#[flui::main]` writes and takes every held dependency from the dylib: a static of one is an
/// import of the image, not a copy of its own. The launcher names the facade and the reload
/// package's loader.
#[test]
fn the_image_exports_its_entry_and_imports_what_the_dylib_holds() {
    use object::{Object as _, ObjectSymbol as _};

    let fixture = Fixture::new(None);
    let metadata = fixture.metadata();
    let plan = Plan::of(&metadata, &id(&metadata, "app")).expect("a plan");
    let built = dev_dylib(&fixture, &plan).expect("the dylib builds");
    let units = fixture.app().join("target/units");
    super::gather_units(&units, &built.units).expect("gather the units");
    let image = builds(&fixture, |builds| {
        builds.image(&plan, &built, &units, &units.join("record.json"))
    })
    .expect("the image builds");
    // The tool's builds write under a target directory of their own, for the host triple: the
    // author's `cargo build` and `cargo build --target <host>` find nothing of theirs to reuse or
    // replace.
    let target = fixture.app().join("target");
    let host = rust_host_triple(&fixture.app()).expect("the host");
    for authors in [target.join("debug"), target.join(&host)] {
        assert!(
            !authors.exists(),
            "the dylib and the image leave the author's `{}` alone",
            authors.display()
        );
    }
    let bytes = std::fs::read(&image).expect("read the image");
    let file = object::File::parse(&*bytes).expect("the image is an object file");
    assert!(
        crate::commands::run::image_session::exports_symbol(&file, b"flui_image_entry")
            .expect("the image's exports"),
        "the image exports its entry"
    );
    let held_static = |name: &[u8]| {
        name.windows(b"3dep4HITS".len())
            .any(|window| window == b"3dep4HITS")
    };
    assert!(
        file.imports()
            .expect("the image's imports")
            .filter_map(Result::ok)
            .any(|import| matches!(import.name(), object::NameOrOrdinal::Name(name) if held_static(name))),
        "the image imports the held crate's static"
    );
    assert!(
        !file
            .symbols()
            .chain(file.dynamic_symbols())
            .any(|symbol| symbol.is_definition() && symbol.name_bytes().is_ok_and(held_static)),
        "the image defines no copy of the held crate's static"
    );
    let launcher: toml::Table = std::fs::read_to_string(
        fixture
            .app()
            .join("target/flui-dev/workspace/launcher/Cargo.toml"),
    )
    .expect("the launcher's manifest")
    .parse()
    .expect("TOML");
    assert_eq!(
        launcher["dependencies"]["flui-hot-reload"]["features"],
        toml::Value::Array(vec!["host-hook".into()])
    );
    let dylib: toml::Table = std::fs::read_to_string(
        fixture
            .app()
            .join("target/flui-dev/workspace/dylib/Cargo.toml"),
    )
    .expect("the dylib's manifest")
    .parse()
    .expect("TOML");
    // The facade with the features the application's build gave it, as the dylib names it, so
    // the two share its unit.
    assert_eq!(
        launcher["dependencies"]["flui"]["features"],
        toml::Value::Array(vec!["fx".into()])
    );
    assert_eq!(
        launcher["dependencies"]["flui"], dylib["dependencies"]["flui"],
        "the launcher names the facade as the dylib does"
    );
}

/// A crate the reload package builds with another feature than the application would be linked
/// twice: the build names it.
#[test]
fn a_crate_built_differently_for_the_dylib_is_named() {
    let fixture = Fixture::new(Some("{ path = \"../../../dep\", features = [\"more\"] }"));
    let metadata = fixture.metadata();
    let plan = Plan::of(&metadata, &id(&metadata, "app")).expect("a plan");
    let error = dev_dylib(&fixture, &plan).expect_err("`dep` has two units");
    let DevDylibError::Units(mismatch) = error else {
        panic!("a unit mismatch, not {error}");
    };
    assert_eq!(mismatch.library, "dep");
    assert!(
        mismatch
            .why
            .contains("[extra, more] for the dylib, [extra] for the application"),
        "{}",
        mismatch.why
    );
}

fn package(source: Option<&str>) -> Package {
    serde_json::from_value::<Package>(serde_json::json!({
        "id": "x", "name": "dep", "version": "1.2.3", "source": source,
        "manifest_path": "/deps/dep/Cargo.toml", "dependencies": [], "targets": [],
        "features": {},
    }))
    .expect("a package of cargo metadata")
}

/// Each source cargo names a package by is named in the generated manifest at the locked version
/// or commit, and one it cannot name is refused with the package.
#[test]
fn each_source_is_named_as_a_manifest_names_it() {
    let git = |reference: Option<(&str, &str)>| Source::Git {
        url: "https://example.com/dep.git".to_owned(),
        reference: reference.map(|(kind, value)| (kind.to_owned(), value.to_owned())),
    };
    let registry = |index: Option<&str>| Source::Registry {
        version: "1.2.3".to_owned(),
        index: index.map(str::to_owned),
    };
    for (source, named) in [
        (None, Source::Path(PathBuf::from("/deps/dep"))),
        (
            Some("registry+https://github.com/rust-lang/crates.io-index"),
            registry(None),
        ),
        (
            Some("sparse+https://index.crates.io/"),
            registry(Some("sparse+https://index.crates.io/")),
        ),
        (
            Some("registry+https://example.com/index"),
            registry(Some("https://example.com/index")),
        ),
        (
            Some("git+https://example.com/dep.git?branch=fix%2Fa%2Bb#0123abcd"),
            git(Some(("branch", "fix/a+b"))),
        ),
        (
            Some("git+https://example.com/dep.git?tag=v1.2.3#0123abcd"),
            git(Some(("tag", "v1.2.3"))),
        ),
        (
            Some("git+https://example.com/dep.git?rev=0123#0123abcd"),
            git(Some(("rev", "0123"))),
        ),
        (Some("git+https://example.com/dep.git#0123abcd"), git(None)),
    ] {
        assert_eq!(
            Source::of(&package(source)).expect("a source a manifest names"),
            named,
            "{source:?}"
        );
    }
    for unknown in [
        "local+/somewhere",
        "git+https://example.com/dep.git?shallow=1#0123abcd",
        "git+https://example.com/dep.git?branch=bad%G0#0123abcd",
        "git+https://example.com/dep.git?branch=bad%+f#0123abcd",
        "git+https://example.com/dep.git?branch=main&rev=0123#0123abcd",
    ] {
        let refused = Source::of(&package(Some(unknown))).expect_err("a source no manifest names");
        assert!(
            matches!(&refused, DevDylibError::UnsupportedSource { package, origin }
                if package == "dep" && origin == unknown),
            "{refused}"
        );
    }
}

/// The generated workspace keeps the application's profiles, its resolver and its patches, a
/// patch's directory made absolute, since the workspace is elsewhere.
#[test]
fn the_workspace_keeps_the_applications_profiles_resolver_and_patches() {
    let root: toml::Table = "[workspace]\nresolver = \"2\"\n\n\
         [profile.dev]\nopt-level = 1\n\n\
         [patch.crates-io]\nserde = { path = \"vendor/serde\" }\nlog = { git = \"https://example.com/log\" }\n"
        .parse()
        .expect("TOML");
    let manifest: toml::Table = super::manifest::workspace(&root, Path::new("/project"))
        .parse()
        .expect("the generated manifest is TOML");
    assert_eq!(manifest["workspace"]["resolver"].as_str(), Some("2"));
    assert_eq!(manifest["profile"], root["profile"]);
    let patch = &manifest["patch"]["crates-io"];
    assert_eq!(
        patch["serde"]["path"].as_str(),
        Some(
            Path::new("/project")
                .join("vendor/serde")
                .to_string_lossy()
                .as_ref()
        )
    );
    assert_eq!(patch["log"], root["patch"]["crates-io"]["log"]);
    let edition_only: toml::Table = "[package]\nname = \"app\"\nedition = \"2024\"\n"
        .parse()
        .expect("TOML");
    let manifest: toml::Table = super::manifest::workspace(&edition_only, Path::new("/project"))
        .parse()
        .expect("TOML");
    assert_eq!(
        manifest["workspace"]["resolver"].as_str(),
        Some("3"),
        "an edition 2024 package's"
    );
    for (root, resolver, case) in [
        (
            "[workspace.package]\nedition = \"2021\"\n\n\
             [package]\nname = \"app\"\nedition.workspace = true\n",
            "2",
            "an edition inherited from the workspace",
        ),
        (
            "[package]\nname = \"app\"\nedition = \"2024\"\nresolver = \"2\"\n",
            "2",
            "the package's own resolver",
        ),
        ("[package]\nname = \"app\"\n", "1", "no edition"),
        (
            "[package]\nname = \"app\"\nedition = \"2027\"\n",
            "3",
            "a later edition",
        ),
    ] {
        let root: toml::Table = root.parse().expect("TOML");
        let manifest: toml::Table = super::manifest::workspace(&root, Path::new("/project"))
            .parse()
            .expect("TOML");
        assert_eq!(
            manifest["workspace"]["resolver"].as_str(),
            Some(resolver),
            "{case}"
        );
    }
}

fn library(name: &str, file: &str, features: &[&str]) -> BuiltLibrary {
    BuiltLibrary {
        package_id: PackageId {
            repr: format!("path+file:///{name}#0.1.0"),
        },
        name: name.to_owned(),
        features: features.iter().map(|&feature| feature.to_owned()).collect(),
        filenames: vec![PathBuf::from(file)],
    }
}

/// The check names a crate the dylib's build did not compile, one built from the same features
/// another way, and a build it could compare nothing of; a host's unit is not compared, and its
/// features are not the ones the dylib holds the crate with.
#[test]
fn the_unit_check_names_each_way_two_builds_disagree() {
    let target = Path::new("/t/x86_64-unknown-linux-gnu");
    let app = library("app", "/t/x86_64-unknown-linux-gnu/debug/libapp.rlib", &[]);
    let reloadable = BTreeSet::from([app.package_id.clone()]);
    let dep = |file: &str| library("dep", file, &["extra"]);
    let check = |application: &[BuiltLibrary], dylib: &[BuiltLibrary]| {
        units::check(application, dylib, &reloadable, target)
    };
    let shared = dep("/t/x86_64-unknown-linux-gnu/debug/libdep-1.rlib");
    assert_eq!(
        check(
            &[app.clone(), shared.clone()],
            std::slice::from_ref(&shared)
        ),
        Ok(())
    );
    let host = dep("/t/debug/libdep-9.rlib");
    assert_eq!(
        check(
            &[app.clone(), shared.clone(), host],
            std::slice::from_ref(&shared)
        ),
        Ok(()),
        "a host unit is linked into no image"
    );
    let missing = check(&[app.clone(), shared.clone()], &[]).expect_err("not in the dylib");
    assert_eq!(missing.library, "dep");
    assert!(
        missing.why.contains("does not compile it"),
        "{}",
        missing.why
    );
    let rebuilt = check(
        &[app, shared],
        &[dep("/t/x86_64-unknown-linux-gnu/debug/libdep-2.rlib")],
    )
    .expect_err("another unit of the same features");
    assert!(
        rebuilt
            .why
            .contains("the same features [extra], but another"),
        "{}",
        rebuilt.why
    );
    let elsewhere = library("app", "/elsewhere/libapp.rlib", &[]);
    let nothing = check(&[elsewhere], &[]).expect_err("nothing was compared");
    assert!(
        nothing.why.contains("no unit was compared"),
        "{}",
        nothing.why
    );
}

/// ADR-0096 §4: a dylib is counted after it links where the host has a budget, and a failure no
/// edit of the application's code can fix leaves the run on the static build: a dylib past the
/// budget, one whose exports cannot be read, and any failure of the dylib's own build, a link
/// past the PE export table among them, whatever line the linker's message starts with. A failure
/// of the application's own build is a build error the next edit retries. Fails if the budget
/// admits one export more, if the count reads nothing, if a host without a budget counts, or if a
/// failure of either kind is read as the other.
#[test]
fn a_dylib_no_application_edit_fixes_leaves_the_static_build() {
    use flui_protocol::overlay::{Diagnostic, Diagnostics};

    assert!(super::within_export_budget(10, 10).is_ok());
    let over = super::within_export_budget(11, 10).expect_err("one export past the budget");
    assert!(
        matches!(
            over,
            DevDylibError::Exports {
                count: 11,
                budget: 10
            }
        ),
        "{over}"
    );
    assert!(over.fixed_only_by_dependencies());
    assert!(
        DevDylibError::UnreadableExports {
            path: PathBuf::from("dylib"),
            why: "truncated".to_owned(),
        }
        .fixed_only_by_dependencies(),
        "an export table that cannot be read is not the application's to fix"
    );
    let failed = |what: &'static str, message: &str| {
        let mut errors = Diagnostics::new();
        errors.push(Diagnostic::new(message.to_owned(), None));
        DevDylibError::Build { what, errors }
    };
    for message in [
        "linking with `link.exe` failed: exit code: 1189",
        "linking with `rust-lld` failed: exit code: 1",
        "linking with `cc` failed: exit status: 1",
    ] {
        assert!(
            failed(super::DYLIB_BUILD, message).fixed_only_by_dependencies(),
            "{message}"
        );
        assert!(
            !failed("application's library", message).fixed_only_by_dependencies(),
            "the application's own build is retried by its next edit: {message}"
        );
    }

    let fixture = Fixture::new(None);
    let metadata = fixture.metadata();
    let plan = Plan::of(&metadata, &id(&metadata, "app")).expect("a plan");
    let uncounted = dev_dylib(&fixture, &plan).expect("the dylib builds");
    assert_eq!(
        uncounted.exports, None,
        "a host without a budget counts nothing"
    );
    let counted = builds_with(&fixture, Some(usize::MAX), |builds| builds.dev_dylib(&plan))
        .expect("the dylib builds within its budget");
    let count = counted.exports.expect("a counted dylib");
    assert!(count > 0, "the dylib exports what the image imports");
    let refused = builds_with(&fixture, Some(count - 1), |builds| builds.dev_dylib(&plan))
        .expect_err("one export past the budget");
    assert!(
        matches!(refused, DevDylibError::Exports { count: refused, .. } if refused == count),
        "{refused}"
    );
}

/// An image's build finds the dylib's units through one directory, gathered afresh for each
/// dylib: a unit listed twice is linked once, and a unit an earlier dylib held and this one does
/// not is gone. Fails if a stale unit stays beside its successor, or a unit is missing.
#[test]
fn the_units_are_gathered_afresh_into_one_directory() {
    let root = tempfile::tempdir().expect("a directory");
    let unit = |dir: &str, name: &str| {
        let path = root.path().join(dir).join(name);
        std::fs::create_dir_all(path.parent().expect("a parent"))
            .expect("make the unit's directory");
        std::fs::write(&path, name).expect("write the unit");
        path
    };
    let view = unit("build/flui-view/1a", "libflui_view-1a.rlib");
    let macros = unit("build/flui-macros/2b", "flui_macros-2b.dll");
    let units = root.path().join("units");
    std::fs::create_dir_all(&units).expect("make the directory");
    std::fs::write(units.join("libstale-0.rlib"), "stale").expect("write a stale unit");

    super::gather_units(&units, &[view.clone(), macros.clone(), view]).expect("gather the units");
    let mut gathered = std::fs::read_dir(&units)
        .expect("read the units")
        .map(|entry| entry.expect("an entry").file_name())
        .collect::<Vec<std::ffi::OsString>>();
    gathered.sort();
    assert_eq!(gathered, ["flui_macros-2b.dll", "libflui_view-1a.rlib"]);
    assert_eq!(
        std::fs::read_to_string(units.join("libflui_view-1a.rlib")).expect("read a unit"),
        "libflui_view-1a.rlib"
    );

    super::gather_units(&units, &[macros]).expect("gather again");
    assert!(
        !units.join("libflui_view-1a.rlib").exists(),
        "a unit the next dylib does not hold is gone"
    );
}

/// A script at `path` that runs the compile it is handed, having written `marker` to the file the
/// recording variable names when `marker` is given.
#[cfg(unix)]
fn wrapper_script(path: &Path, marker: Option<&str>) {
    use std::os::unix::fs::PermissionsExt as _;

    let record = marker.map_or_else(String::new, |marker| {
        format!(
            "printf {marker} > \"${}\"\n",
            super::image_compile::RECORD_VARIABLE
        )
    });
    std::fs::write(path, format!("#!/bin/sh\n{record}exec \"$@\"\n")).expect("the script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .expect("the script runs");
}

/// ADR-0394 §1: an image's build through cargo names the recorder its rustc wrapper, with the file
/// to record in, so the wrapper sees the image's compile; a project whose cargo configuration
/// names a wrapper of its own keeps it, and nothing is recorded.
#[cfg(unix)]
#[test]
fn an_image_build_names_the_recorder_unless_the_author_names_a_wrapper() {
    let fixture = Fixture::new(None);
    let metadata = fixture.metadata();
    let plan = Plan::of(&metadata, &id(&metadata, "app")).expect("a plan");
    let built = dev_dylib(&fixture, &plan).expect("the dylib builds");
    let app = fixture.app();
    let units = app.join("target/units");
    super::gather_units(&units, &built.units).expect("gather the units");
    let recorder = fixture.root.join("recorder");
    wrapper_script(&recorder, Some("recorded"));
    let host = rust_host_triple(&app).expect("the host");
    let image = |record: &Path| {
        Builds {
            workspace_root: &app,
            library_manifest: &app.join("Cargo.toml"),
            target_directory: &app.join("target"),
            host: &host,
            profile: None,
            features: &[],
            env: &[],
            export_budget: None,
            recorder: Some(&recorder),
        }
        .image(&plan, &built, &units, record)
        .expect("the image builds")
    };

    // A wrapper the host running the test names (an `sccache` in the environment or the user's
    // configuration) is the author's to the build as much as one the project names.
    let hosts_wrapper = super::image_compile::authored_wrapper(
        |name| std::env::var_os(name),
        &crate::build::toolchain::cargo_config::tables_by_precedence(
            &app,
            crate::build::toolchain::cargo_config::cargo_home(&app),
        ),
    );
    let record = fixture.root.join("record");
    image(&record);
    assert_eq!(
        std::fs::read_to_string(&record).ok().as_deref(),
        (!hosts_wrapper).then_some("recorded"),
        "the image's build ran the recorder with the record's file, unless the host names a \
         wrapper"
    );

    let authored = fixture.root.join("authored");
    wrapper_script(&authored, None);
    std::fs::write(
        app.join(".cargo/config.toml"),
        format!(
            "[build]\nrustflags = [\"--cfg\", \"fixture_author\"]\nrustc-wrapper = {:?}\n",
            authored.display().to_string()
        ),
    )
    .expect("the author's wrapper");
    let lib = app.join("src/lib.rs");
    let source = std::fs::read_to_string(&lib).expect("the library");
    std::fs::write(&lib, format!("{source}\npub fn edited() {{}}\n")).expect("an edit");
    let second = fixture.root.join("second");
    image(&second);
    assert!(
        !second.exists(),
        "the author's wrapper builds the image, and records nothing"
    );
}
