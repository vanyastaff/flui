//! The generated workspace: the dylib and the launcher, with the application's lock file, profiles
//! and patches, so cargo resolves for it the graph it resolved for the application.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use cargo_metadata::PackageId;
use toml::{Table, Value};

use super::{
    DYLIB_PACKAGE, FACADE_PACKAGE, LAUNCHER_PACKAGE, Plan, RELOAD_HOOK_FEATURE, RELOAD_PACKAGE,
    Source,
};

/// The edition of the generated crates.
const EDITION: &str = "2024";

/// Writes the workspace of `plan` into `dir`: each held dependency with the `features` the
/// application's build gave it for the target (a dependency that build did not compile there is
/// left out: another platform's, or an optional one only a development dependency turns on), and
/// the profiles, patches and resolver of the application's workspace root manifest
/// `root_manifest`, beside which its lock file is copied.
///
/// # Errors
///
/// When a file cannot be read or written.
pub(super) fn write(
    dir: &Path,
    plan: &Plan,
    features: &BTreeMap<&PackageId, &[String]>,
    root_manifest: &Path,
) -> std::io::Result<()> {
    let root: Table = std::fs::read_to_string(root_manifest)?
        .parse()
        .map_err(std::io::Error::other)?;
    let root_dir = root_manifest.parent().unwrap_or(Path::new("."));
    let files = [
        (PathBuf::from("Cargo.toml"), workspace(&root, root_dir)),
        (PathBuf::from("dylib/Cargo.toml"), dylib(plan, features)),
        (
            PathBuf::from("dylib/src/lib.rs"),
            dylib_source(plan, features),
        ),
        (
            PathBuf::from("launcher/Cargo.toml"),
            launcher(plan, features),
        ),
        (
            PathBuf::from("launcher/src/main.rs"),
            LAUNCHER_SOURCE.to_owned(),
        ),
    ];
    for (path, text) in files {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // An unchanged manifest keeps its time, so cargo builds nothing again.
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            std::fs::write(&path, text)?;
        }
    }
    // Cargo adds the generated packages to the copied lock file, so the copy is compared with the
    // application's lock as last copied, kept beside it, and replaced only when that one changed.
    let lock = root_dir.join("Cargo.lock");
    if lock.is_file() {
        let application = std::fs::read(&lock)?;
        let copied = dir.join(COPIED_LOCK);
        let workspace_lock = dir.join("Cargo.lock");
        if std::fs::read(&copied).ok().as_deref() != Some(application.as_slice())
            || !workspace_lock.is_file()
        {
            std::fs::write(&workspace_lock, &application)?;
            std::fs::write(&copied, &application)?;
        }
    }
    Ok(())
}

/// The application's lock file as the workspace's was last copied from it.
const COPIED_LOCK: &str = "Cargo.lock.application";

/// The workspace's manifest.
pub(super) fn workspace(root: &Table, root_dir: &Path) -> String {
    let mut workspace = Table::new();
    workspace.insert(
        "members".into(),
        Value::Array(vec!["dylib".into(), "launcher".into()]),
    );
    workspace.insert("resolver".into(), resolver(root).into());
    let mut manifest = Table::new();
    manifest.insert("workspace".into(), workspace.into());
    if let Some(profile) = root.get("profile") {
        manifest.insert("profile".into(), profile.clone());
    }
    if let Some(Value::Table(patch)) = root.get("patch") {
        let mut patch = patch.clone();
        for (_, source) in &mut patch {
            let Value::Table(source) = source else {
                continue;
            };
            for (_, spec) in source {
                absolute_path(spec, root_dir);
            }
        }
        manifest.insert("patch".into(), patch.into());
    }
    toml::to_string(&manifest).expect("BUG: a table of strings, arrays and tables serializes")
}

/// The resolver the application's workspace uses: the workspace's, else its root package's, else
/// that package's edition's, the edition inherited from `workspace.package` included.
fn resolver(root: &Table) -> &str {
    let workspace = root.get("workspace");
    let package = root.get("package");
    let named = workspace
        .and_then(|workspace| workspace.get("resolver"))
        .or_else(|| package.and_then(|package| package.get("resolver")))
        .and_then(Value::as_str);
    if let Some(resolver) = named {
        return resolver;
    }
    let edition = package
        .and_then(|package| package.get("edition"))
        .and_then(|edition| match edition {
            Value::Table(inherited)
                if inherited.get("workspace") == Some(&Value::Boolean(true)) =>
            {
                workspace
                    .and_then(|workspace| workspace.get("package"))
                    .and_then(|package| package.get("edition"))
            }
            edition => Some(edition),
        })
        .and_then(Value::as_str);
    match edition {
        Some(edition) if edition.parse::<u16>().is_ok_and(|year| year >= 2024) => "3",
        Some("2021") => "2",
        _ => "1",
    }
}

/// `spec`'s `path`, made absolute against `root_dir`: the generated workspace is elsewhere.
fn absolute_path(spec: &mut Value, root_dir: &Path) {
    let Some(path) = spec.get_mut("path") else {
        return;
    };
    if let Some(relative) = path.as_str() {
        *path = root_dir
            .join(relative)
            .to_string_lossy()
            .into_owned()
            .into();
    }
}

/// The table that names `source` in a manifest.
fn dependency(package: &str, source: &Source) -> Table {
    let mut spec = Table::new();
    spec.insert("package".into(), package.into());
    match source {
        Source::Path(dir) => {
            spec.insert("path".into(), dir.to_string_lossy().into_owned().into());
        }
        Source::Registry { version, index } => {
            spec.insert("version".into(), format!("={version}").into());
            if let Some(index) = index {
                spec.insert("registry-index".into(), index.clone().into());
            }
        }
        Source::Git { url, reference } => {
            spec.insert("git".into(), url.clone().into());
            if let Some((kind, value)) = reference {
                spec.insert(kind.clone(), value.clone().into());
            }
        }
    }
    spec
}

fn package(name: &str) -> Table {
    let mut package = Table::new();
    package.insert("name".into(), name.into());
    package.insert("version".into(), "0.0.0".into());
    package.insert("edition".into(), EDITION.into());
    package.insert("publish".into(), false.into());
    package
}

/// The dylib's manifest.
fn dylib(plan: &Plan, features: &BTreeMap<&PackageId, &[String]>) -> String {
    let mut lib = Table::new();
    lib.insert("crate-type".into(), Value::Array(vec!["dylib".into()]));
    let mut dependencies = Table::new();
    for held in &plan.dylib_dependencies {
        let Some(features) = features.get(&held.id) else {
            continue;
        };
        let mut spec = dependency(&held.package, &held.source);
        spec.insert("default-features".into(), false.into());
        spec.insert(
            "features".into(),
            Value::Array(features.iter().map(|name| name.as_str().into()).collect()),
        );
        dependencies.insert(held.key.clone(), spec.into());
    }
    let mut manifest = Table::new();
    manifest.insert("package".into(), package(DYLIB_PACKAGE).into());
    manifest.insert("lib".into(), lib.into());
    manifest.insert("dependencies".into(), dependencies.into());
    toml::to_string(&manifest).expect("BUG: a table of strings, arrays and tables serializes")
}

/// The dylib's source: one `extern crate` of each held dependency the application's build compiled, so
/// rustc links each into it.
fn dylib_source(plan: &Plan, features: &BTreeMap<&PackageId, &[String]>) -> String {
    let mut source = String::from(
        "//! Generated by `flui run`: every dependency of the application's reloadable crates,\n\
         //! linked once for the launcher and each image (ADR-0096 §3).\n\n",
    );
    for held in plan
        .dylib_dependencies
        .iter()
        .filter(|held| features.contains_key(&held.id))
    {
        use std::fmt::Write as _;
        let name = held.key.replace('-', "_");
        writeln!(source, "extern crate {name} as _;")
            .expect("BUG: writing to a String cannot fail");
    }
    source
}

/// The launcher's manifest: the dylib, the facade with the features the dylib gives it (so the two
/// share its unit), and the reload package with its host hooks.
fn launcher(plan: &Plan, features: &BTreeMap<&PackageId, &[String]>) -> String {
    let mut dependencies = Table::new();
    let mut dylib = Table::new();
    dylib.insert("path".into(), "../dylib".into());
    dependencies.insert(DYLIB_PACKAGE.into(), dylib.into());
    if let Some(facade) = plan.facade() {
        let mut spec = dependency(&facade.package, &facade.source);
        spec.insert("default-features".into(), false.into());
        let features = features.get(&facade.id).copied().unwrap_or_default();
        spec.insert(
            "features".into(),
            Value::Array(features.iter().map(|name| name.as_str().into()).collect()),
        );
        dependencies.insert(FACADE_PACKAGE.into(), spec.into());
    }
    let mut reload = dependency(RELOAD_PACKAGE, &plan.reload);
    reload.insert(
        "features".into(),
        Value::Array(vec![RELOAD_HOOK_FEATURE.into()]),
    );
    dependencies.insert(RELOAD_PACKAGE.into(), reload.into());
    let mut manifest = Table::new();
    manifest.insert("package".into(), package(LAUNCHER_PACKAGE).into());
    manifest.insert("dependencies".into(), dependencies.into());
    toml::to_string(&manifest).expect("BUG: a table of strings, arrays and tables serializes")
}

/// The launcher's source. It links the dylib, and with it std as a shared library, and runs the
/// facade's development launch with the reload package's image loader, which reads the build
/// manifest its argument names (ADR-0394 §1).
const LAUNCHER_SOURCE: &str =
    "//! Generated by `flui run`: the process every image of the application runs in \
(ADR-0096 §3, ADR-0394 §1). Its argument is the build manifest that names the image to load.

extern crate flui_dev_dylib as _;

fn main() -> std::process::ExitCode {
    let Some(manifest) = std::env::args_os().nth(1) else {
        eprintln!(\"usage: flui-dev-launcher <build manifest>\");
        return std::process::ExitCode::FAILURE;
    };
    match flui::app::__entry::launch(flui_hot_reload::ImageReloadHook::new(manifest)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        // `launch` has logged why.
        Err(_) => std::process::ExitCode::FAILURE,
    }
}
";
