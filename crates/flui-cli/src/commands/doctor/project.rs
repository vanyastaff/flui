//! The project section of `flui doctor`: what the crates the project links
//! declare for its manifests (ADR-0307), and whether a manifest FLUI does
//! not write carries it.
//!
//! Check ids are stable, for agents and CI reading `--json`:
//! `project.declarations` (the graph's declarations read), `project.android-manifest`
//! (the project's own Android manifest), `project.single-instance` (a Linux or
//! Windows build that opens links or files keeps one instance),
//! `project.windows-identity` (a project targeting Windows: what its MSIX
//! package would be, refused as the build refuses it) and
//! `project.manifest` (one per `--manifest` path, the path in the event's
//! `path`).

use std::path::{Path, PathBuf};

use super::{Check, Fix, Status};
use crate::BuildTarget;
use crate::build::android_manifest;
use crate::build::error::BuildError;
use crate::build::msix::{self, DeclaredPackage};
use crate::build::platform::Profile;
use crate::commands::build::UnitSelection;
use crate::config::Project;
use crate::declarations::verify::{Manifest, ManifestKind, Missing};
use crate::declarations::{Build, Declarations};

const SECTION: &str = "project";

/// The note on an Android manifest that is not Gradle's merged one.
const NOT_MERGED: &str = "checked as written, not as Gradle's merged manifest: entries that \
                          library manifests merge in are not seen";

/// The note on declarations naming an associated domain when the run does
/// not fetch the domains' files.
const DOMAINS_NOT_FETCHED: &str = "`flui doctor --domains` fetches each associated domain's \
                                   apple-app-site-association and assetlinks.json";

/// The project checks for `dir`: the declarations, whether its desktop builds
/// keep one instance and the project's own Android manifest when `dir` is a
/// FLUI project, then each of `manifests`, then, when `domains` asks for it,
/// each associated domain's files, of the member `unit` selects.
pub(super) fn project_checks(
    dir: &Path,
    manifests: &[PathBuf],
    domains: bool,
    unit: &UnitSelection,
) -> Vec<Check> {
    let mut checks = Vec::new();
    let project = dir.join("flui.toml").is_file();
    if project {
        checks.push(declarations_check(dir, domains));
        checks.push(one_instance_check(dir));
        checks.extend(windows_identity_check(dir));
        if dir.join("platforms").join("android").is_dir() {
            checks.push(android_manifest_check(dir));
        }
    }
    for path in manifests {
        checks.push(manifest_check(dir, path).with_path(Some(path.clone())));
    }
    if domains {
        if project {
            checks.extend(super::domains::domain_checks(
                dir,
                &super::domains::Https::new(),
                unit,
                &crate::build::apple_signing::profile_app_id_prefix,
            ));
        } else {
            checks.push(Check::failing(
                "project.domains",
                SECTION,
                "Associated domains",
                Status::Error,
                "the current directory is not a FLUI project: it has no flui.toml".to_owned(),
                None,
            ));
        }
    }
    checks
}

fn declarations_check(dir: &Path, domains_fetched: bool) -> Check {
    const ID: &str = "project.declarations";
    const TITLE: &str = "Manifest declarations";
    let targets: Vec<&str> = [ManifestKind::Android, ManifestKind::ApplePrivacy]
        .into_iter()
        .flat_map(ManifestKind::targets)
        .copied()
        .collect();
    match Declarations::collect(Build::at(dir), &targets) {
        Ok(declarations) => {
            let permissions = declarations.android_permissions().count();
            let reasons: usize = declarations
                .apple_accessed_apis()
                .map(|(_, reasons)| reasons.len())
                .sum();
            let schemes = declarations.url_schemes().count();
            let domains = declarations.associated_domains().count();
            let file_types = declarations.file_types().count();
            let opens = if schemes + domains + file_types == 0 {
                String::new()
            } else {
                format!(
                    "; the application opens {schemes} URL scheme(s), {domains} associated \
                     domain(s), {file_types} file type(s)"
                )
            };
            let check = Check::ok(
                ID,
                SECTION,
                TITLE,
                format!(
                    "{permissions} Android permission(s), {reasons} Apple accessed-API \
                     reason(s){opens}"
                ),
            );
            if domains > 0 && !domains_fetched {
                check.with_note(DOMAINS_NOT_FETCHED)
            } else {
                check
            }
        }
        Err(error) => Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Error,
            error.to_string(),
            Some(Fix::manual(
                "correct the crate's [package.metadata.flui.declares]; `flui build` refuses it too",
            )),
        ),
    }
}

/// The Linux and Windows targets whose builds keep one instance of an
/// application that opens links or files.
const ONE_INSTANCE_TARGETS: [&str; 2] = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"];

/// What `flui build` and `flui run` refuse of a desktop build: an
/// application that opens URL schemes or file types on Linux or Windows
/// without flui's `single-instance` feature.
fn one_instance_check(dir: &Path) -> Check {
    const ID: &str = "project.single-instance";
    const TITLE: &str = "One desktop instance";
    let mut refused = Vec::new();
    for target in ONE_INSTANCE_TARGETS {
        let declarations = match Declarations::collect(Build::at(dir), &[target]) {
            Ok(declarations) => declarations,
            Err(error) => {
                return Check::failing(ID, SECTION, TITLE, Status::Error, error.to_string(), None);
            }
        };
        if let Err(error) = declarations.require_one_instance(target) {
            refused.push(error.to_string());
        }
    }
    if refused.is_empty() {
        Check::ok(
            ID,
            SECTION,
            TITLE,
            "a later launch on Linux or Windows reaches the running instance, or the \
             application opens no link or file there"
                .to_owned(),
        )
    } else {
        Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Error,
            refused.join("; "),
            Some(Fix::manual(
                "add `features = [\"single-instance\"]` to the `flui` dependency in Cargo.toml; \
                 `flui build` and `flui run` refuse the desktop build until then",
            )),
        )
    }
}

/// What `flui build windows --release --msix` would make of the project in
/// `dir`, for a project whose `[build] target_platforms` name Windows (in
/// any case): the build's own identity and signing resolution
/// ([`DeclaredPackage::try_new`]), each refusal a failure with the text the
/// build prints. Two refusals are warnings: an unset certificate password
/// (the build's environment may hold it) and, on a host other than Windows,
/// a signing key (a Windows job signs the package). A missing
/// `[signing.windows] publisher` is a warning too, since the package is
/// then an unsigned test package.
///
/// The targets are read before the file is loaded whole, so a project that
/// does not target Windows gets no check whatever else its `flui.toml`
/// holds; a file that is not TOML, whose targets cannot be read, and a
/// Windows project's file that does not load are failures. `None` for a
/// project that does not target Windows.
fn windows_identity_check(dir: &Path) -> Option<Check> {
    const ID: &str = "project.windows-identity";
    const TITLE: &str = "Windows package identity";
    let failing =
        |status: Status, detail: String| Check::failing(ID, SECTION, TITLE, status, detail, None);
    let path = dir.join("flui.toml");
    match crate::config::targets_windows(&path) {
        Ok(false) => return None,
        Ok(true) => {}
        Err(error) => {
            return Some(failing(
                Status::Error,
                format!(
                    "flui.toml does not load, so its target platforms cannot be read: {}",
                    crate::format_error_chain(&error)
                ),
            ));
        }
    }
    let config = match crate::config::FluiConfig::load_from(&path) {
        Ok(config) => config,
        Err(error) => {
            return Some(failing(
                Status::Error,
                format!(
                    "flui.toml does not load: {}",
                    crate::format_error_chain(&error)
                ),
            ));
        }
    };
    let project = Project {
        config,
        dir: dir.to_path_buf(),
    };
    let declared = DeclaredPackage::try_new(
        &project,
        Profile::Release,
        BuildTarget::Windows.target_triple(),
        cfg!(windows),
        &|name| std::env::var_os(name),
    );
    Some(match declared {
        Ok(declared) if declared.identity().is_test_package() => Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Warn,
            "flui.toml names no [signing.windows] publisher, so `flui build windows --msix` \
             makes a test package, installed only with `Add-AppxPackage -AllowUnsigned`"
                .to_owned(),
            Some(Fix::manual(
                "add `publisher = \"CN=…\"` under [signing.windows] in flui.toml: the subject of \
                 the certificate that signs the package",
            )),
        ),
        Ok(declared) => Check::ok(
            ID,
            SECTION,
            TITLE,
            format!(
                "an MSIX package is published as {}",
                declared.identity().publisher()
            ),
        ),
        Err(refusal @ (msix::Error::PasswordUnset | msix::Error::SigningNeedsWindows)) => {
            failing(Status::Warn, BuildError::from(refusal).to_string())
        }
        Err(refusal) => failing(Status::Error, BuildError::from(refusal).to_string()),
    })
}

fn android_manifest_check(dir: &Path) -> Check {
    const ID: &str = "project.android-manifest";
    const TITLE: &str = "Android manifest";
    let path = android_manifest::path_in(dir);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Check::ok(ID, SECTION, TITLE, "`flui build` generates it".to_owned());
        }
        Err(error) => {
            return Check::failing(
                ID,
                SECTION,
                TITLE,
                Status::Error,
                format!("cannot read it: {error}"),
                None,
            )
            .with_path(Some(path));
        }
    };
    if android_manifest::is_generated(&text) {
        return Check::ok(
            ID,
            SECTION,
            TITLE,
            "generated by `flui build`, which rewrites it on every build".to_owned(),
        )
        .with_path(Some(path));
    }
    let lacks = Manifest::parse(text.as_bytes())
        .and_then(|manifest| {
            let declarations =
                Declarations::collect(Build::at(dir), ManifestKind::Android.targets())
                    .map_err(|error| error.to_string())?;
            Ok(manifest.missing(&declarations))
        })
        .map_or_else(
            |reason| format!("; it {reason}"),
            |missing| lacking(&missing),
        );
    Check::failing(
        ID,
        SECTION,
        TITLE,
        Status::Error,
        format!("not written by `flui build`, which refuses it{lacks}"),
        Some(Fix::manual(
            "move what you added into flui.toml or a crate's declarations, delete the file, and \
             build again: `flui build` generates it (ADR-0307)",
        )),
    )
    .with_path(Some(path))
    .with_note(NOT_MERGED)
}

fn manifest_check(dir: &Path, path: &Path) -> Check {
    const ID: &str = "project.manifest";
    const TITLE: &str = "Manifest";
    let failing = |detail: String, fix: Option<Fix>| {
        Check::failing(ID, SECTION, TITLE, Status::Error, detail, fix)
    };
    let manifest = match std::fs::read(path)
        .map_err(|error| format!("cannot be read: {error}"))
        .and_then(|bytes| Manifest::parse(&bytes))
    {
        Ok(manifest) => manifest,
        Err(reason) => return failing(format!("the file {reason}"), None),
    };
    let declarations = match Declarations::collect(Build::at(dir), manifest.kind().targets()) {
        Ok(declarations) => declarations,
        Err(error) => return failing(error.to_string(), None),
    };
    let missing = manifest.missing(&declarations);
    let check = if missing.is_empty() {
        Check::ok(
            ID,
            SECTION,
            TITLE,
            "declares everything the linked crates declare".to_owned(),
        )
    } else {
        let lines: Vec<&str> = missing
            .iter()
            .map(|missing| missing.line.as_str())
            .collect();
        failing(
            format!("lacks {}", entries(&missing)),
            Some(Fix::manual(format!("add {}", lines.join("; ")))),
        )
    };
    let merged = path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|name| name.starts_with("merged_manifest"))
    });
    if manifest.kind() == ManifestKind::Android && !merged {
        check.with_note(NOT_MERGED)
    } else {
        check
    }
}

/// `"; it lacks …"`, or nothing when `missing` is empty.
fn lacking(missing: &[Missing]) -> String {
    if missing.is_empty() {
        String::new()
    } else {
        format!("; it lacks {}", entries(missing))
    }
}

/// Each missing entry with the crates that declare it.
fn entries(missing: &[Missing]) -> String {
    let entries: Vec<String> = missing.iter().map(ToString::to_string).collect();
    entries.join(", ")
}
