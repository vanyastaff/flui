//! One unit per crate (ADR-0096 §4): every crate the application's library links outside its
//! reloadable crates is the very unit the dylib holds, or rustc links a second copy of it into
//! every image without an error.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use cargo_metadata::PackageId;

use crate::build::toolchain::cargo_messages::BuiltLibrary;

/// A crate the application's build and the dylib's would each link a copy of.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "`{library}` is built differently for the development dylib than for the application, so \
     every image would link a copy of its own: {why}"
)]
pub(crate) struct UnitMismatch {
    /// The crate's library, as a `use` names it.
    pub(crate) library: String,
    /// What differs.
    pub(crate) why: String,
}

/// Compares the library units of the `application`'s build with the `dylib`'s, leaving out the
/// `reloadable` crates, which only the application's build compiles, and every unit outside
/// `target_output`, the target's own output directory ([`on_target`]). The first crate whose
/// units differ, or that the dylib's build did not compile, is named; so is an application's
/// build with no reloadable unit under `target_output`, where nothing would be compared.
///
/// # Errors
///
/// [`UnitMismatch`] for that crate.
pub(crate) fn check(
    application: &[BuiltLibrary],
    dylib: &[BuiltLibrary],
    reloadable: &BTreeSet<PackageId>,
    target_output: &Path,
) -> Result<(), UnitMismatch> {
    let held = units(dylib, target_output);
    let application = units(application, target_output);
    if !application.keys().any(|id| reloadable.contains(*id)) {
        return Err(UnitMismatch {
            library: "the application's library".to_owned(),
            why: format!(
                "its build wrote none of it under {}, so no unit was compared",
                target_output.display()
            ),
        });
    }
    for (id, unit) in application {
        if reloadable.contains(id) {
            continue;
        }
        let mismatch = |why: String| UnitMismatch {
            library: unit.name.to_owned(),
            why,
        };
        let Some(held) = held.get(id) else {
            return Err(mismatch("the dylib's build does not compile it".to_owned()));
        };
        if held.files == unit.files {
            continue;
        }
        return Err(mismatch(if held.features == unit.features {
            format!(
                "the same features [{}], but another profile, flag or dependency",
                unit.features.join(", ")
            )
        } else {
            format!(
                "features [{}] for the dylib, [{}] for the application",
                held.features.join(", "),
                unit.features.join(", ")
            )
        }));
    }
    Ok(())
}

/// Whether `library` is a unit compiled for the target, under its output directory
/// `target_output`: a build script's dependency or a procedural macro is compiled for the host,
/// apart, and linked into no image.
pub(crate) fn on_target(library: &BuiltLibrary, target_output: &Path) -> bool {
    library
        .filenames
        .iter()
        .all(|file| file.starts_with(target_output))
}

/// One package's library unit in a build.
struct Unit<'a> {
    name: &'a str,
    files: BTreeSet<&'a PathBuf>,
    features: &'a [String],
}

/// The units of `built` compiled for the target, by package.
fn units<'a>(built: &'a [BuiltLibrary], target_output: &Path) -> BTreeMap<&'a PackageId, Unit<'a>> {
    let mut units: BTreeMap<&PackageId, Unit<'_>> = BTreeMap::new();
    for library in built
        .iter()
        .filter(|library| on_target(library, target_output))
    {
        let unit = units.entry(&library.package_id).or_insert_with(|| Unit {
            name: &library.name,
            files: BTreeSet::new(),
            features: &library.features,
        });
        unit.files.extend(&library.filenames);
    }
    units
}

/// The features each package's unit compiled for the target was built with, by package: a crate
/// compiled for the host as well (a build dependency, a procedural macro's) has a unit of its own
/// there, with features of its own, which are not the ones the dylib must hold it with.
pub(crate) fn target_features<'a>(
    built: &'a [BuiltLibrary],
    target_output: &Path,
) -> BTreeMap<&'a PackageId, &'a [String]> {
    built
        .iter()
        .filter(|library| on_target(library, target_output))
        .map(|library| (&library.package_id, library.features.as_slice()))
        .collect()
}
