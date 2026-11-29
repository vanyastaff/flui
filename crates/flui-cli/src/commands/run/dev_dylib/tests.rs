use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use cargo_metadata::{Metadata, Package, PackageId};

use super::{Builds, DevDylibError, Plan, Source};
use crate::build::util::environment::rust_host_triple;

/// A project on disk: an application whose library depends on a workspace member, on a crate
/// outside the workspace with a feature, and on a procedural macro, with a development
/// dependency that turns on another feature, and a stand-in facade beside it that holds the
/// reload package, which depends on `reload_dep` when given (a dependency spec of `dep`).
struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new(reload_dep: Option<&str>) -> Self {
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
             [dependencies]\nflui = { path = \"../flui\" }\nmember = { path = \"member\" }\n\
             dep = { path = \"../dep\", features = [\"extra\"] }\nmac = { path = \"../mac\" }\n\n\
             [dev-dependencies]\ndep = { path = \"../dep\", features = [\"dev-only\"] }\n\n\
             [profile.dev.package.\"*\"]\nopt-level = 1\n",
        );
        write(
            "app/src/lib.rs",
            "pub fn run() -> u32 { dep::value() + member::value() }\n",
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
             [features]\nextra = []\ndev-only = []\nmore = []\n",
        );
        write("dep/src/lib.rs", "pub fn value() -> u32 { 1 }\n");
        write(
            "leaf/Cargo.toml",
            "[package]\nname = \"leaf\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        );
        write("leaf/src/lib.rs", "pub const VALUE: u32 = 2;\n");
        write(
            "mac/Cargo.toml",
            "[package]\nname = \"mac\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n\
             [lib]\nproc-macro = true\n",
        );
        write("mac/src/lib.rs", "");
        write(
            "flui/Cargo.toml",
            "[package]\nname = \"flui\"\nversion = \"0.2.0\"\nedition = \"2024\"\n",
        );
        write("flui/src/lib.rs", "");
        let reload_deps = reload_dep.map_or_else(String::new, |spec| format!("dep = {spec}\n"));
        write(
            "flui/packages/flui-hot-reload/Cargo.toml",
            &format!(
                "[package]\nname = \"flui-hot-reload\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\n\
                 [dependencies]\n{reload_deps}"
            ),
        );
        write("flui/packages/flui-hot-reload/src/lib.rs", "");
        Self { _dir: dir, root }
    }

    fn app(&self) -> PathBuf {
        self.root.join("app")
    }

    fn metadata(&self) -> Metadata {
        cargo_metadata::MetadataCommand::new()
            .current_dir(self.app())
            .other_options(vec!["--offline".to_owned()])
            .exec()
            .expect("cargo metadata of the fixture")
    }
}

fn id(metadata: &Metadata, name: &str) -> PackageId {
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
    let held: Vec<&str> = plan.held.iter().map(|held| held.key.as_str()).collect();
    assert_eq!(held, ["dep", "flui", "leaf"]);
    assert_eq!(
        plan.reload,
        Source::Path(fixture.root.join("flui/packages/flui-hot-reload"))
    );
}

/// The tool's builds of the fixture's application, for `host`, under its `target/`.
fn dev_dylib(fixture: &Fixture, plan: &Plan) -> Result<super::DevDylib, DevDylibError> {
    let app = fixture.app();
    let host = rust_host_triple(&app).expect("the host");
    Builds {
        workspace_root: &app,
        library_manifest: &app.join("Cargo.toml"),
        target_directory: &app.join("target"),
        host: &host,
        profile: None,
    }
    .dev_dylib(plan)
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
    assert!(built.launcher.is_file(), "{}", built.launcher.display());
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
            Some("git+https://example.com/dep.git?branch=main#0123abcd"),
            Source::Git {
                url: "https://example.com/dep.git".to_owned(),
                rev: "0123abcd".to_owned(),
            },
        ),
        (
            Some("git+https://example.com/dep.git#0123abcd"),
            Source::Git {
                url: "https://example.com/dep.git".to_owned(),
                rev: "0123abcd".to_owned(),
            },
        ),
    ] {
        assert_eq!(
            Source::of(&package(source)).expect("a source a manifest names"),
            named,
            "{source:?}"
        );
    }
    let refused = Source::of(&package(Some("local+/somewhere"))).expect_err("an unknown kind");
    assert!(
        matches!(&refused, DevDylibError::UnsupportedSource { package, origin }
            if package == "dep" && origin == "local+/somewhere"),
        "{refused}"
    );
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
}
