//! What the crates an application links ask of its platform manifests
//! (ADR-0307).
//!
//! Any crate of the application's graph, FLUI's own included, states what it
//! needs from the manifests in `[package.metadata.flui.declares]`; a Cargo
//! feature of the crate carries its own part under `features.<feature>`, so a
//! disabled feature removes both its code and its declarations. The CLI reads
//! the crates the build of a target links, each with the features that build
//! enables for it ([`linked`]): a dev-dependency, a build script's dependency
//! and a procedural macro declare nothing, since the artifact holds none of
//! their code. It joins every declaration and writes the result into the
//! manifests it generates (`build::android_manifest`, `build::ios_package`,
//! `build::apple_opening`, `build::linux_desktop`).
//!
//! The table is strict: an unknown key is an error naming the crate, and
//! `schema` names the version of the keys the crate uses, so a crate written
//! for a newer CLI is refused by name instead of being half-applied. Keys
//! arrive with their first consumer: version 1 has `android.permissions` and
//! `apple.privacy.accessed-apis`, version 2 adds `android.dex`,
//! `android.java` and `android.proguard`: the compiled Java classes a crate
//! ships, their sources and the R8 rules that keep what native code reaches,
//! version 3 adds `url-schemes`, `associated-domains` and `file-types`: what
//! the application opens, which the operating system has to know before it
//! hands the application a link or a file, and version 4 adds
//! `android.providers`: the content providers a crate ships, which Android
//! starts only when the manifest declares them, and version 5 adds
//! `windows.capabilities`, `windows.restricted-capabilities` and
//! `windows.device-capabilities` for MSIX `AppxManifest.xml`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Display, Formatter};
use std::path::{Path, PathBuf};

use cargo_metadata::{DependencyKind, Metadata, Package, PackageId};
use serde::Deserialize;

use crate::build::BuiltPackage;
use crate::build::error::{BuildError, BuildResult};
use linked::{Edges, LinkedBuild, LinkedCrates};
pub(crate) use opening::{AssociatedDomain, FileType, UrlScheme};
use provider::{AndroidProvider, AuthoritySuffix, JavaClassName};

pub(crate) mod capability;
mod linked;
pub(crate) mod opening;
mod provider;
pub(crate) mod verify;

/// The newest `schema` this CLI reads.
pub(crate) const SCHEMA: u32 = 5;

/// The key under `[package.metadata.flui]` that holds a crate's
/// declarations.
const KEY: &str = "declares";

/// The crate and feature that keep one instance of a Linux or Windows
/// application, so that a later launch hands the running instance the link
/// or file it was started with (ADR-0254 §4).
const ONE_INSTANCE: (&str, &str) = ("flui-native", "single-instance");

/// What a build compiles, which decides the crates its artifact links.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Selection<'a> {
    /// What cargo builds by default in the build's directory: the package
    /// there, or at a workspace's root its default member. A root with
    /// several default members selects no one application.
    Default,
    /// The library or a binary of the workspace member of this name.
    Package(&'a str),
    /// An example of the workspace member of this name, which links the
    /// member's dev-dependencies as well.
    Example(&'a str),
}

/// One build of an application, as cargo is asked for it: where, of what,
/// and with which features beyond the defaults.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Build<'a> {
    dir: &'a Path,
    selection: Selection<'a>,
    /// Those the target built requires.
    required: &'a [String],
    features: &'a [String],
}

impl<'a> Build<'a> {
    /// The build plain `cargo build` makes in `dir`.
    #[must_use]
    pub(crate) fn at(dir: &'a Path) -> Self {
        Self {
            dir,
            selection: Selection::Default,
            required: &[],
            features: &[],
        }
    }

    /// The build of `selection` instead of cargo's default.
    #[must_use]
    pub(crate) fn selecting(self, selection: Selection<'a>) -> Self {
        Self { selection, ..self }
    }

    /// The build that made an artifact: of `package`, the member it
    /// selected, with the features its target requires, or without one what
    /// cargo builds by default.
    #[must_use]
    pub(crate) fn of_built(self, package: Option<&'a BuiltPackage>) -> Self {
        let Some(package) = package else {
            return self.selecting(Selection::Default);
        };
        let selection = if package.links_dev_dependencies {
            Selection::Example(&package.name)
        } else {
            Selection::Package(&package.name)
        };
        self.selecting(selection)
            .requiring(&package.required_features)
    }

    /// The build of a target that requires `required`, which [`Self::features`] does not replace.
    #[must_use]
    fn requiring(self, required: &'a [String]) -> Self {
        Self { required, ..self }
    }

    /// The build that also turns on `features`, each as `cargo --features`
    /// takes it, such as `flui/driver`.
    #[must_use]
    pub(crate) fn features(self, features: &'a [String]) -> Self {
        Self { features, ..self }
    }
}

/// The package cargo builds by default in the directory `metadata` was read
/// in: the package there, or at a workspace's root, virtual or not, its one
/// default member.
///
/// # Errors
///
/// A root whose default members are several: each is an application of its
/// own, and one application's manifests do not join another's declarations,
/// so the build has to name the one it is for.
fn default_package(metadata: &Metadata) -> BuildResult<&Package> {
    if !metadata.workspace_default_members.is_available() {
        return Err(BuildError::Other(
            "cargo metadata names no default members of the workspace; cargo 1.71 or newer does"
                .to_owned(),
        ));
    }
    match metadata.workspace_default_packages().as_slice() {
        [package] => Ok(package),
        packages => Err(BuildError::invalid_config(
            "default-members",
            format!(
                "cargo builds {} here, and an application's manifests declare what one \
                 application links; run in the application's directory or name its package",
                if packages.is_empty() {
                    "no package".to_owned()
                } else {
                    packages
                        .iter()
                        .map(|package| format!("`{}`", package.name))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ),
        )),
    }
}

/// Whether a crate is an application of the graph or a dependency of one.
/// The URLs an application opens are the application's own: `#[flui::main]`
/// carries the crate's lists into the run, which opens only those, so a
/// dependency that declared a scheme would register a link the run refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CrateRole {
    /// The package the build compiles, whatever else of the build depends
    /// on it (an example's dev-dependency may).
    Application,
    /// A crate the build links for the application.
    Dependency,
}

/// Whether `name` is two or more `.`-separated labels, each an ASCII Java
/// identifier (letters, digits and `_`, not led by a digit): the grammar of
/// an Android permission name and of a Java binary class name.
fn is_dotted_java_name(name: &str) -> bool {
    name.split('.').count() >= 2
        && name.split('.').all(|label| {
            label.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}

/// An Android permission a crate needs, such as
/// `android.permission.INTERNET`: two or more `.`-separated labels, each an
/// ASCII Java identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct AndroidPermission(String);

impl AndroidPermission {
    /// Parse `name`.
    ///
    /// # Errors
    ///
    /// Why `name` is not a permission name.
    pub(crate) fn try_new(name: impl Into<String>) -> Result<Self, String> {
        let name = name.into();
        if is_dotted_java_name(&name) {
            Ok(Self(name))
        } else {
            Err(format!(
                "`{name}` is not a permission name: two or more dot-separated labels of ASCII \
                 letters, digits and `_`, each starting with a letter or `_`"
            ))
        }
    }

    /// The permission's name, as the manifest's `<uses-permission>` states it.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for AndroidPermission {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Self::try_new(name)
    }
}

impl Display for AndroidPermission {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One crate's `[package.metadata.flui.declares]`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Declares {
    /// The version of the keys the crate uses.
    schema: u32,
    /// What the crate needs from the Android manifest whatever its features.
    /// (Every key of [`Part`] is repeated here: `deny_unknown_fields` does
    /// not combine with `flatten`.)
    #[serde(default)]
    android: AndroidPart,
    /// What the crate needs from Apple's manifests whatever its features.
    #[serde(default)]
    apple: ApplePart,
    /// What the crate needs from the Windows MSIX manifest (schema 5).
    #[serde(default)]
    windows: WindowsPart,
    /// The application's own URL schemes (schema 3).
    #[serde(default)]
    url_schemes: Vec<UrlScheme>,
    /// The web domains whose links open the application (schema 3).
    #[serde(default)]
    associated_domains: Vec<AssociatedDomain>,
    /// The file types the application opens (schema 3).
    #[serde(default)]
    file_types: Vec<FileType>,
    /// What each feature of the crate adds when it is enabled.
    #[serde(default)]
    features: BTreeMap<String, Part>,
}

/// The declarations of one crate, or of one of its features.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Part {
    #[serde(default)]
    android: AndroidPart,
    #[serde(default)]
    apple: ApplePart,
    #[serde(default)]
    windows: WindowsPart,
    #[serde(default)]
    url_schemes: Vec<UrlScheme>,
    #[serde(default)]
    associated_domains: Vec<AssociatedDomain>,
    #[serde(default)]
    file_types: Vec<FileType>,
}

/// What a crate's table, or one feature's part of it, says the application
/// opens.
#[derive(Clone, Copy)]
struct Opening<'a> {
    url_schemes: &'a [UrlScheme],
    associated_domains: &'a [AssociatedDomain],
    file_types: &'a [FileType],
}

impl<'a> Opening<'a> {
    fn of_declares(declares: &'a Declares) -> Self {
        Self {
            url_schemes: &declares.url_schemes,
            associated_domains: &declares.associated_domains,
            file_types: &declares.file_types,
        }
    }

    fn of_part(part: &'a Part) -> Self {
        Self {
            url_schemes: &part.url_schemes,
            associated_domains: &part.associated_domains,
            file_types: &part.file_types,
        }
    }

    fn is_empty(self) -> bool {
        self.url_schemes.is_empty()
            && self.associated_domains.is_empty()
            && self.file_types.is_empty()
    }
}

/// What a crate needs from Apple's manifests.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct ApplePart {
    /// The privacy manifest (`PrivacyInfo.xcprivacy`).
    #[serde(default)]
    privacy: PrivacyPart,
}

/// What a crate puts in the privacy manifest.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct PrivacyPart {
    /// Each required-reason API the crate's code calls, with its reasons.
    #[serde(default)]
    accessed_apis: Vec<AccessedApi>,
}

/// One `NSPrivacyAccessedAPITypes` entry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessedApi {
    category: PrivacyCategory,
    reasons: Vec<PrivacyReason>,
}

/// A category of Apple's required-reason APIs: an API in one is refused at
/// upload unless the privacy manifest states why it is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
pub(crate) enum PrivacyCategory {
    /// `stat`, `fstat`, `getattrlist`, file creation and modification dates.
    #[serde(rename = "NSPrivacyAccessedAPICategoryFileTimestamp")]
    FileTimestamp,
    /// `systemUptime`, `mach_absolute_time`.
    #[serde(rename = "NSPrivacyAccessedAPICategorySystemBootTime")]
    SystemBootTime,
    /// The free or total disk space.
    #[serde(rename = "NSPrivacyAccessedAPICategoryDiskSpace")]
    DiskSpace,
    /// The list of active keyboards.
    #[serde(rename = "NSPrivacyAccessedAPICategoryActiveKeyboards")]
    ActiveKeyboards,
    /// `NSUserDefaults`.
    #[serde(rename = "NSPrivacyAccessedAPICategoryUserDefaults")]
    UserDefaults,
}

impl PrivacyCategory {
    /// The category's key in the privacy manifest.
    #[must_use]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::FileTimestamp => "NSPrivacyAccessedAPICategoryFileTimestamp",
            Self::SystemBootTime => "NSPrivacyAccessedAPICategorySystemBootTime",
            Self::DiskSpace => "NSPrivacyAccessedAPICategoryDiskSpace",
            Self::ActiveKeyboards => "NSPrivacyAccessedAPICategoryActiveKeyboards",
            Self::UserDefaults => "NSPrivacyAccessedAPICategoryUserDefaults",
        }
    }
}

/// An approved reason code, such as `C617.1`: four upper-case hexadecimal
/// digits, a `.` and a number.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct PrivacyReason(String);

impl PrivacyReason {
    /// Parse `code`.
    ///
    /// # Errors
    ///
    /// Why `code` is not a reason code.
    pub(crate) fn try_new(code: impl Into<String>) -> Result<Self, String> {
        let code = code.into();
        let well_formed = code.split_once('.').is_some_and(|(id, number)| {
            id.len() == 4
                && id
                    .chars()
                    .all(|c| c.is_ascii_digit() || c.is_ascii_uppercase() && c.is_ascii_hexdigit())
                && !number.is_empty()
                && number.chars().all(|c| c.is_ascii_digit())
        });
        if well_formed {
            Ok(Self(code))
        } else {
            Err(format!(
                "`{code}` is not an approved-reason code such as `C617.1`: four upper-case \
                 hexadecimal digits, `.` and a number"
            ))
        }
    }

    /// The code, as the privacy manifest states it.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for PrivacyReason {
    type Error = String;

    fn try_from(code: String) -> Result<Self, String> {
        Self::try_new(code)
    }
}

/// A Windows AppX capability name such as `internetClient`, `broadFileSystemAccess`,
/// `webcam` or `microphone`: 1 to 64 ASCII letters or digits starting with a letter.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct WindowsCapability(String);

impl WindowsCapability {
    /// Parse `name`.
    ///
    /// # Errors
    ///
    /// Why `name` is not a valid AppX capability name.
    pub(crate) fn try_new(name: impl Into<String>) -> Result<Self, String> {
        let name = name.into();
        let valid = !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .next()
                .is_some_and(|first| first.is_ascii_alphabetic())
            && name.bytes().all(|byte| byte.is_ascii_alphanumeric());
        if valid {
            Ok(Self(name))
        } else {
            Err(format!(
                "`{name}` is not a Windows MSIX capability name: 1 to 64 ASCII letters or \
                 digits starting with a letter (such as `internetClient` or `webcam`)"
            ))
        }
    }

    /// The capability's name, as `AppxManifest.xml` states it.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for WindowsCapability {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        Self::try_new(name)
    }
}

impl Display for WindowsCapability {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// What a crate needs from the Windows MSIX `AppxManifest.xml` `<Capabilities>` section (schema 5).
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct WindowsPart {
    /// Standard capabilities (`<Capability Name="..."/>`).
    #[serde(default)]
    capabilities: Vec<WindowsCapability>,
    /// Restricted capabilities (`<rescap:Capability Name="..."/>`), in addition to `runFullTrust`.
    #[serde(default)]
    restricted_capabilities: Vec<WindowsCapability>,
    /// Device capabilities (`<DeviceCapability Name="..."/>`).
    #[serde(default)]
    device_capabilities: Vec<WindowsCapability>,
}

impl WindowsPart {
    fn is_empty(&self) -> bool {
        self.capabilities.is_empty()
            && self.restricted_capabilities.is_empty()
            && self.device_capabilities.is_empty()
    }
}

/// What a crate needs from the Android manifest and the APK.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct AndroidPart {
    /// Each `<uses-permission>`.
    #[serde(default)]
    permissions: Vec<AndroidPermission>,
    /// A dex the crate ships, which the APK carries (schema 2): the crate's
    /// compiled Java classes, which the Activity's class loader reads.
    #[serde(default)]
    dex: Option<CratePath>,
    /// The directory of the Java sources that dex is compiled from (schema
    /// 2), which a Gradle build compiles itself.
    #[serde(default)]
    java: Option<CratePath>,
    /// The R8 rules that keep what native code reaches in those classes
    /// (schema 2), which a minified Gradle release applies.
    #[serde(default)]
    proguard: Option<CratePath>,
    /// Each content provider the crate ships (schema 4), which the manifest
    /// declares inside `<application>`.
    #[serde(default)]
    providers: Vec<AndroidProvider>,
}

/// A path inside a crate's directory, as its declarations name it:
/// `/`-separated, relative, never climbing out (`..`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub(crate) struct CratePath(String);

impl CratePath {
    /// Parse `path`.
    ///
    /// # Errors
    ///
    /// Why `path` is not a relative path inside the crate.
    pub(crate) fn try_new(path: impl Into<String>) -> Result<Self, String> {
        let path = path.into();
        let inside = !path.is_empty()
            && !path.starts_with('/')
            && !path.contains(['\\', ':'])
            && path
                .split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..");
        if inside {
            Ok(Self(path))
        } else {
            Err(format!(
                "`{path}` is not a path inside the crate: relative, `/`-separated, without `.`, \
                 `..`, `\\` or `:`"
            ))
        }
    }

    /// The path under the crate directory `crate_dir`.
    #[must_use]
    pub(crate) fn under(&self, crate_dir: &Path) -> PathBuf {
        self.0
            .split('/')
            .fold(crate_dir.to_path_buf(), |path, part| path.join(part))
    }
}

impl TryFrom<String> for CratePath {
    type Error = String;

    fn try_from(path: String) -> Result<Self, String> {
        Self::try_new(path)
    }
}

impl Display for CratePath {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A content provider of the joined declarations: its class and the crates
/// that declare it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeclaredProvider {
    class: JavaClassName,
    crates: BTreeSet<String>,
}

/// Every declaration of the crates an application links, joined, with the
/// crates that ask for each.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(crate) struct Declarations {
    android_permissions: BTreeMap<AndroidPermission, BTreeSet<String>>,
    /// Each dex a crate ships, by crate and then path: the order of the APK's
    /// `classes.dex`, `classes2.dex`, ….
    android_dex: BTreeSet<(String, PathBuf)>,
    /// Each directory of Java sources, by crate and then path.
    android_java: BTreeSet<(String, PathBuf)>,
    /// Each R8 rules file, by crate and then path.
    android_proguard: BTreeSet<(String, PathBuf)>,
    /// Each content provider, by the suffix of its authority.
    android_providers: BTreeMap<AuthoritySuffix, DeclaredProvider>,
    apple_accessed_apis: BTreeMap<PrivacyCategory, BTreeMap<PrivacyReason, BTreeSet<String>>>,
    windows_capabilities: BTreeMap<WindowsCapability, BTreeSet<String>>,
    windows_restricted_capabilities: BTreeMap<WindowsCapability, BTreeSet<String>>,
    windows_device_capabilities: BTreeMap<WindowsCapability, BTreeSet<String>>,
    url_schemes: BTreeMap<UrlScheme, BTreeSet<String>>,
    associated_domains: BTreeMap<AssociatedDomain, BTreeSet<String>>,
    file_types: BTreeMap<FileType, BTreeSet<String>>,
    /// The file types the application crate itself declares, which an Apple
    /// bundle may export as its own (ADR-0361); a type only a dependency
    /// declares is one the application opens, not one it defines.
    application_file_types: BTreeSet<FileType>,
    /// Whether a graph joined here links `flui-native` with its
    /// `single-instance` feature, the code that hands a later launch on
    /// Linux and Windows to the running instance.
    one_instance: bool,
}

impl Declarations {
    /// The declarations of `build` for each of `targets` (Rust target
    /// triples): of the crates the build's artifact links for that target,
    /// each with the features the build enables for it.
    ///
    /// # Errors
    ///
    /// The failure of `cargo metadata` or of `cargo tree`,
    /// [`BuildError::InvalidConfig`] for a crate whose declarations are
    /// malformed, for a selected package no workspace member has the name
    /// of, and for cargo's default selection at a root with several default
    /// members.
    pub(crate) fn collect(build: Build<'_>, targets: &[&str]) -> BuildResult<Self> {
        let mut joined = Self::default();
        let features = [build.required, build.features].concat();
        for target in targets {
            let mut options = vec!["--filter-platform".to_owned(), (*target).to_owned()];
            if !features.is_empty() {
                options.extend(["--features".to_owned(), features.join(",")]);
            }
            let metadata = cargo_metadata::MetadataCommand::new()
                .current_dir(build.dir)
                .other_options(options)
                .exec()
                .map_err(|error| {
                    BuildError::Other(format!("cargo metadata for {target}: {error}"))
                })?;
            let member = |name: &str| {
                metadata
                    .workspace_packages()
                    .into_iter()
                    .find(|package| package.name.as_str() == name)
                    .ok_or_else(|| {
                        BuildError::invalid_config(
                            "package",
                            format!("the workspace has no member named `{name}`"),
                        )
                    })
            };
            let (root, edges) = match build.selection {
                Selection::Default => (default_package(&metadata)?, Edges::Normal),
                Selection::Package(name) => (member(name)?, Edges::Normal),
                Selection::Example(name) => (member(name)?, Edges::NormalAndDev),
            };
            let linked = LinkedCrates::read(
                &LinkedBuild {
                    dir: build.dir,
                    target,
                    edges,
                    root,
                    features: &features,
                },
                &metadata,
            )?;
            joined.join(Self::of_build(&metadata, root, edges, &linked)?)?;
        }
        Ok(joined)
    }

    /// The declarations of the crates the build of `root` links: the
    /// crates of `linked` the root reaches in `metadata`'s graph by normal
    /// edges, itself included, and for an example's build
    /// ([`Edges::NormalAndDev`]) by the root's own dev-dependencies too,
    /// each with the features `linked` gives it. The root is the
    /// application; every other crate is a dependency.
    ///
    /// `metadata` has the crates' tables and the edges between them, but
    /// its features and its crates are those of everything the workspace
    /// can build; `linked` has the crates and the features of this build.
    fn of_build(
        metadata: &Metadata,
        root: &Package,
        edges: Edges,
        linked: &LinkedCrates,
    ) -> BuildResult<Self> {
        let resolve = metadata.resolve.as_ref().ok_or_else(|| {
            BuildError::Other("cargo metadata resolved no dependency graph".to_owned())
        })?;
        let packages: BTreeMap<&PackageId, &Package> = metadata
            .packages
            .iter()
            .map(|package| (&package.id, package))
            .collect();
        // The crates `node` depends on by an edge of a kind `follows` takes.
        fn dependencies_of(
            node: &cargo_metadata::Node,
            follows: impl Fn(DependencyKind) -> bool,
        ) -> impl Iterator<Item = &PackageId> {
            node.deps
                .iter()
                .filter(move |dependency| {
                    dependency.dep_kinds.iter().any(|kind| follows(kind.kind))
                })
                .map(|dependency| &dependency.pkg)
        }
        let nodes: BTreeMap<&PackageId, &cargo_metadata::Node> =
            resolve.nodes.iter().map(|node| (&node.id, node)).collect();
        // Whether an example's build links the dev-dependencies of `id`: only
        // the root's own.
        let links_dev = |id: &PackageId| edges == Edges::NormalAndDev && root.id == *id;
        // The crates the artifact links, each with its features, found from
        // the root, which `linked` holds. A build edge is not followed:
        // what a build script depends on is linked into the script. A
        // dependency `linked` does not hold is one this build leaves out,
        // such as an optional one only a dev-dependency's feature turns on.
        let mut built: BTreeMap<&PackageId, (&Package, &BTreeSet<String>)> = BTreeMap::new();
        let mut pending: Vec<&PackageId> = vec![&root.id];
        while let Some(id) = pending.pop() {
            let Some(crate_built) = packages
                .get(id)
                .and_then(|package| Some((*package, linked.features_of(id)?)))
            else {
                continue;
            };
            if built.insert(id, crate_built).is_some() {
                continue;
            }
            let links_dev = links_dev(id);
            pending.extend(nodes.get(id).into_iter().flat_map(|node| {
                dependencies_of(node, move |kind| match kind {
                    DependencyKind::Normal => true,
                    DependencyKind::Development => links_dev,
                    _ => false,
                })
            }));
        }
        let mut joined = Self::default();
        for (id, (package, features)) in &built {
            let role = if **id == root.id {
                CrateRole::Application
            } else {
                CrateRole::Dependency
            };
            joined.add(package, features, role)?;
            if package.name.as_str() == ONE_INSTANCE.0 && features.contains(ONE_INSTANCE.1) {
                joined.one_instance = true;
            }
        }
        Ok(joined)
    }

    /// What `package`, a dependency of `application`, declares alone for
    /// `targets` (Rust target triples): with the features the application's
    /// build for each target enables for it, whatever the host, joined over
    /// the targets that link it; nothing when none does. `metadata` is the
    /// graph `cargo metadata` resolves at `app_dir`, the application's
    /// directory, for every platform.
    ///
    /// # Errors
    ///
    /// As [`Declarations::collect`], for this one crate's table.
    pub(crate) fn of_linked_crate(
        app_dir: &Path,
        metadata: &Metadata,
        application: &Package,
        package: &Package,
        targets: &[&str],
    ) -> BuildResult<Self> {
        let mut declarations = Self::default();
        for target in targets {
            let linked = LinkedCrates::read(
                &LinkedBuild {
                    dir: app_dir,
                    target,
                    edges: Edges::Normal,
                    root: application,
                    features: &[],
                },
                metadata,
            )?;
            if let Some(features) = linked.features_of(&package.id) {
                declarations.add(package, features, CrateRole::Dependency)?;
            }
        }
        Ok(declarations)
    }

    /// Add what `package`, a crate of `role`, declares, with `features`
    /// enabled.
    fn add(
        &mut self,
        package: &Package,
        features: &BTreeSet<String>,
        role: CrateRole,
    ) -> BuildResult<()> {
        let Some(table) = package.metadata.get("flui").and_then(|flui| flui.get(KEY)) else {
            return Ok(());
        };
        let name = package.name.as_str();
        let refused = |reason: String| {
            BuildError::invalid_config(format!("{name}'s [package.metadata.flui.{KEY}]"), reason)
        };
        let declares = Declares::deserialize(table).map_err(|error| refused(error.to_string()))?;
        if declares.schema == 0 || declares.schema > SCHEMA {
            return Err(refused(format!(
                "states schema {}, and this flui-cli reads schema 1 to {SCHEMA}; update flui-cli",
                declares.schema
            )));
        }
        if let Some(unknown) = declares
            .features
            .keys()
            .find(|feature| !package.features.contains_key(feature.as_str()))
        {
            return Err(refused(format!(
                "declares for feature `{unknown}`, which {name} does not have"
            )));
        }
        if role == CrateRole::Dependency
            && std::iter::once(Opening::of_declares(&declares))
                .chain(declares.features.values().map(Opening::of_part))
                .any(|opening| {
                    !opening.url_schemes.is_empty() || !opening.associated_domains.is_empty()
                })
        {
            return Err(refused(format!(
                "declares `url-schemes` or `associated-domains`, and other crates of the \
                 build depend on {name}: the application declares the links it opens"
            )));
        }
        self.add_android(package, declares.schema, &declares.android)?;
        self.add_apple(name, &declares.apple)?;
        self.add_windows(name, declares.schema, &declares.windows)?;
        self.add_opening(name, role, declares.schema, Opening::of_declares(&declares))?;
        for (feature, part) in &declares.features {
            if features.contains(feature) {
                self.add_android(package, declares.schema, &part.android)?;
                self.add_apple(name, &part.apple)?;
                self.add_windows(name, declares.schema, &part.windows)?;
                self.add_opening(name, role, declares.schema, Opening::of_part(part))?;
            }
        }
        Ok(())
    }

    /// Add what `crate_name`'s table, a crate of `role` that states `schema`,
    /// says the application opens. Two crates giving one extension two types
    /// is refused: the system can open a file by one type only.
    fn add_opening(
        &mut self,
        crate_name: &str,
        role: CrateRole,
        schema: u32,
        opening: Opening<'_>,
    ) -> BuildResult<()> {
        if opening.is_empty() {
            return Ok(());
        }
        let refused = |reason: String| {
            BuildError::invalid_config(
                format!("{crate_name}'s [package.metadata.flui.{KEY}]"),
                reason,
            )
        };
        if schema < 3 {
            return Err(refused(
                "declares what the application opens (`url-schemes`, `associated-domains`, \
                 `file-types`), which schema 3 introduced; state `schema = 3`"
                    .to_owned(),
            ));
        }
        for file_type in opening.file_types {
            self.add_file_type(file_type.clone(), [crate_name.to_owned()])
                .map_err(refused)?;
            if role == CrateRole::Application {
                self.application_file_types.insert(file_type.clone());
            }
        }
        for scheme in opening.url_schemes {
            self.url_schemes
                .entry(scheme.clone())
                .or_default()
                .insert(crate_name.to_owned());
        }
        for domain in opening.associated_domains {
            self.associated_domains
                .entry(domain.clone())
                .or_default()
                .insert(crate_name.to_owned());
        }
        Ok(())
    }

    /// Add `file_type`, declared by `crates`, unless another type already
    /// holds its extension: the system opens a file by one type only, so two
    /// MIME types for one extension are refused, whether two crates of one
    /// build state them or one crate states them for two targets.
    ///
    /// # Errors
    ///
    /// Why the type is refused, naming the extension, both MIME types and
    /// the crates that declared the one already held.
    fn add_file_type(
        &mut self,
        file_type: FileType,
        crates: impl IntoIterator<Item = String>,
    ) -> Result<(), String> {
        if let Some((other, others)) = self
            .file_types
            .iter()
            .find(|(other, _)| other.extension() == file_type.extension() && **other != file_type)
        {
            return Err(format!(
                "declares `.{}` as {}, and {} declares it as {}",
                file_type.extension(),
                file_type.mime(),
                others.iter().cloned().collect::<Vec<_>>().join(", "),
                other.mime()
            ));
        }
        self.file_types.entry(file_type).or_default().extend(crates);
        Ok(())
    }

    fn add_windows(
        &mut self,
        crate_name: &str,
        schema: u32,
        windows: &WindowsPart,
    ) -> BuildResult<()> {
        if windows.is_empty() {
            return Ok(());
        }
        if schema < 5 {
            return Err(BuildError::invalid_config(
                format!("{crate_name}'s [package.metadata.flui.{KEY}]"),
                "declares `windows` MSIX capabilities, which schema 5 introduced; state \
                 `schema = 5`"
                    .to_owned(),
            ));
        }
        for capability in &windows.capabilities {
            self.windows_capabilities
                .entry(capability.clone())
                .or_default()
                .insert(crate_name.to_owned());
        }
        for capability in &windows.restricted_capabilities {
            self.windows_restricted_capabilities
                .entry(capability.clone())
                .or_default()
                .insert(crate_name.to_owned());
        }
        for capability in &windows.device_capabilities {
            self.windows_device_capabilities
                .entry(capability.clone())
                .or_default()
                .insert(crate_name.to_owned());
        }
        Ok(())
    }

    fn add_apple(&mut self, crate_name: &str, apple: &ApplePart) -> BuildResult<()> {
        for api in &apple.privacy.accessed_apis {
            if api.reasons.is_empty() {
                return Err(BuildError::invalid_config(
                    format!("{crate_name}'s [package.metadata.flui.{KEY}]"),
                    format!(
                        "declares {} with no reasons; Apple refuses an accessed API without one",
                        api.category.as_str()
                    ),
                ));
            }
            let reasons = self.apple_accessed_apis.entry(api.category).or_default();
            for reason in &api.reasons {
                reasons
                    .entry(reason.clone())
                    .or_default()
                    .insert(crate_name.to_owned());
            }
        }
        Ok(())
    }

    /// Add the Android part of `package`'s table, which states `schema`.
    fn add_android(
        &mut self,
        package: &Package,
        schema: u32,
        android: &AndroidPart,
    ) -> BuildResult<()> {
        let crate_name = package.name.as_str();
        for permission in &android.permissions {
            self.android_permissions
                .entry(permission.clone())
                .or_default()
                .insert(crate_name.to_owned());
        }
        self.add_android_providers(crate_name, schema, &android.providers)?;
        let refused = |reason: String| {
            BuildError::invalid_config(
                format!("{crate_name}'s [package.metadata.flui.{KEY}]"),
                reason,
            )
        };
        let crate_dir = package
            .manifest_path
            .parent()
            .map_or_default(|dir| dir.as_std_path().to_path_buf());
        let parts = [
            ("dex", &android.dex, false, &mut self.android_dex),
            ("java", &android.java, true, &mut self.android_java),
            (
                "proguard",
                &android.proguard,
                false,
                &mut self.android_proguard,
            ),
        ];
        for (key, path, is_dir, joined) in parts {
            let Some(path) = path else { continue };
            if schema < 2 {
                return Err(refused(format!(
                    "declares android.{key}, which schema 2 introduced; state `schema = 2`"
                )));
            }
            let resolved = path.under(&crate_dir);
            let present = if is_dir {
                resolved.is_dir()
            } else {
                resolved.is_file()
            };
            if !present {
                return Err(refused(format!(
                    "declares android.{key} = \"{path}\", and {} is no {}",
                    resolved.display(),
                    if is_dir { "directory" } else { "file" }
                )));
            }
            joined.insert((crate_name.to_owned(), resolved));
        }
        Ok(())
    }

    /// Add the content providers `crate_name`'s table, which states
    /// `schema`, declares.
    fn add_android_providers(
        &mut self,
        crate_name: &str,
        schema: u32,
        providers: &[AndroidProvider],
    ) -> BuildResult<()> {
        if providers.is_empty() {
            return Ok(());
        }
        let refused = |reason: String| {
            BuildError::invalid_config(
                format!("{crate_name}'s [package.metadata.flui.{KEY}]"),
                reason,
            )
        };
        if schema < 4 {
            return Err(refused(
                "declares android.providers, which schema 4 introduced; state `schema = 4`"
                    .to_owned(),
            ));
        }
        for provider in providers {
            self.add_android_provider(
                provider.authority.clone(),
                provider.class.clone(),
                [crate_name.to_owned()],
            )
            .map_err(refused)?;
        }
        Ok(())
    }

    /// Add the provider `class` under the authority suffix `authority`,
    /// declared by `crates`. Android registers one provider per authority
    /// and the manifest merger one element per class, so a suffix another
    /// class holds, or a class another suffix holds, is refused; the same
    /// pair again joins its declarers.
    ///
    /// # Errors
    ///
    /// Why the provider is refused, naming the suffix, both classes or both
    /// suffixes, and the crates that declared the one already held.
    fn add_android_provider(
        &mut self,
        authority: AuthoritySuffix,
        class: JavaClassName,
        crates: impl IntoIterator<Item = String>,
    ) -> Result<(), String> {
        let named =
            |crates: &BTreeSet<String>| crates.iter().cloned().collect::<Vec<_>>().join(", ");
        if let Some(held) = self.android_providers.get(&authority)
            && held.class != class
        {
            return Err(format!(
                "declares {class} as the provider of `{authority}`, and {} declares {} as it",
                named(&held.crates),
                held.class
            ));
        }
        if let Some((other, held)) = self
            .android_providers
            .iter()
            .find(|(other, held)| held.class == class && **other != authority)
        {
            return Err(format!(
                "declares {class} as the provider of `{authority}`, and {} declares it as the \
                 provider of `{other}`: one class is one provider",
                named(&held.crates)
            ));
        }
        self.android_providers
            .entry(authority)
            .or_insert_with(|| DeclaredProvider {
                class,
                crates: BTreeSet::new(),
            })
            .crates
            .extend(crates);
        Ok(())
    }

    /// Add what `other`, the declarations of another target's build (or of
    /// another manifest's crates), says.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidConfig`] when `other` gives an extension a MIME
    /// type other than the one this already holds ([`Self::add_file_type`]).
    pub(crate) fn join(&mut self, other: Self) -> BuildResult<()> {
        for (file_type, crates) in other.file_types {
            let declarers = crates.iter().cloned().collect::<Vec<_>>().join(", ");
            self.add_file_type(file_type, crates).map_err(|reason| {
                BuildError::invalid_config(
                    format!("{declarers}'s [package.metadata.flui.{KEY}]"),
                    format!("{reason}, for another target of the build"),
                )
            })?;
        }
        for (permission, crates) in other.android_permissions {
            self.android_permissions
                .entry(permission)
                .or_default()
                .extend(crates);
        }
        for (authority, provider) in other.android_providers {
            let declarers = provider
                .crates
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            self.add_android_provider(authority, provider.class, provider.crates)
                .map_err(|reason| {
                    BuildError::invalid_config(
                        format!("{declarers}'s [package.metadata.flui.{KEY}]"),
                        format!("{reason}, for another target of the build"),
                    )
                })?;
        }
        self.android_dex.extend(other.android_dex);
        self.android_java.extend(other.android_java);
        self.android_proguard.extend(other.android_proguard);
        for (category, reasons) in other.apple_accessed_apis {
            let joined = self.apple_accessed_apis.entry(category).or_default();
            for (reason, crates) in reasons {
                joined.entry(reason).or_default().extend(crates);
            }
        }
        for (capability, crates) in other.windows_capabilities {
            self.windows_capabilities
                .entry(capability)
                .or_default()
                .extend(crates);
        }
        for (capability, crates) in other.windows_restricted_capabilities {
            self.windows_restricted_capabilities
                .entry(capability)
                .or_default()
                .extend(crates);
        }
        for (capability, crates) in other.windows_device_capabilities {
            self.windows_device_capabilities
                .entry(capability)
                .or_default()
                .extend(crates);
        }
        for (scheme, crates) in other.url_schemes {
            self.url_schemes.entry(scheme).or_default().extend(crates);
        }
        for (domain, crates) in other.associated_domains {
            self.associated_domains
                .entry(domain)
                .or_default()
                .extend(crates);
        }
        self.application_file_types
            .extend(other.application_file_types);
        self.one_instance |= other.one_instance;
        Ok(())
    }

    /// What one crate's `[package.metadata.flui.declares]`, given as TOML,
    /// declares of the parts no crate directory resolves: what the
    /// application opens, its accessed APIs and its Android content
    /// providers. The crate is the application.
    #[cfg(test)]
    pub(crate) fn of_table(crate_name: &str, table: &str) -> Self {
        Self::of_table_as(crate_name, CrateRole::Application, table)
    }

    /// [`Declarations::of_table`] for a crate the application depends on.
    #[cfg(test)]
    pub(crate) fn of_dependency_table(crate_name: &str, table: &str) -> Self {
        Self::of_table_as(crate_name, CrateRole::Dependency, table)
    }

    #[cfg(test)]
    fn of_table_as(crate_name: &str, role: CrateRole, table: &str) -> Self {
        let declares: Declares =
            toml::from_str(table).expect("BUG: a test's declarations table parses");
        let mut declarations = Self::default();
        declarations
            .add_apple(crate_name, &declares.apple)
            .expect("BUG: a test's accessed APIs are well formed");
        declarations
            .add_windows(crate_name, declares.schema, &declares.windows)
            .expect("BUG: a test's windows capabilities are well formed");
        declarations
            .add_opening(
                crate_name,
                role,
                declares.schema,
                Opening::of_declares(&declares),
            )
            .expect("BUG: a test's opened types are well formed");
        declarations
            .add_android_providers(crate_name, declares.schema, &declares.android.providers)
            .expect("BUG: a test's providers are well formed");
        declarations
    }

    /// Whether the application crate itself declares `file_type`, rather
    /// than only a crate it links.
    pub(crate) fn is_application_type(&self, file_type: &FileType) -> bool {
        self.application_file_types.contains(file_type)
    }

    /// Every URL scheme the application opens, in order, with the crates
    /// that declare it.
    pub(crate) fn url_schemes(&self) -> impl Iterator<Item = (&UrlScheme, &BTreeSet<String>)> {
        self.url_schemes.iter()
    }

    /// Every web domain whose links open the application, in order, with the
    /// crates that declare it.
    pub(crate) fn associated_domains(
        &self,
    ) -> impl Iterator<Item = (&AssociatedDomain, &BTreeSet<String>)> {
        self.associated_domains.iter()
    }

    /// Every file type the application opens, in order of extension, with
    /// the crates that declare it.
    pub(crate) fn file_types(&self) -> impl Iterator<Item = (&FileType, &BTreeSet<String>)> {
        self.file_types.iter()
    }

    /// Standard Windows MSIX capabilities (`<Capability Name="..."/>`).
    pub(crate) fn windows_capabilities(
        &self,
    ) -> impl Iterator<Item = (&WindowsCapability, &BTreeSet<String>)> {
        self.windows_capabilities.iter()
    }

    /// Restricted Windows MSIX capabilities (`<rescap:Capability Name="..."/>`).
    pub(crate) fn windows_restricted_capabilities(
        &self,
    ) -> impl Iterator<Item = (&WindowsCapability, &BTreeSet<String>)> {
        self.windows_restricted_capabilities.iter()
    }

    /// Windows MSIX device capabilities (`<DeviceCapability Name="..."/>`).
    pub(crate) fn windows_device_capabilities(
        &self,
    ) -> impl Iterator<Item = (&WindowsCapability, &BTreeSet<String>)> {
        self.windows_device_capabilities.iter()
    }

    /// Refuse a build for `target` that opens URL schemes or file types on a
    /// Linux or Windows desktop without one instance.
    ///
    /// There the desktop starts the application with the link or file, and
    /// only `flui`'s `single-instance` feature hands that launch to an
    /// instance already running; without it every link opens a second
    /// process. Any other target keeps one instance itself or has none to
    /// keep.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidConfig`] naming what the application opens and
    /// the feature to turn on.
    pub(crate) fn require_one_instance(&self, target: &str) -> BuildResult<()> {
        let desktop =
            target.contains("-windows-") || crate::build::desktop::is_linux_triple(target);
        if !desktop || self.one_instance {
            return Ok(());
        }
        let opens: Vec<String> = self
            .url_schemes
            .keys()
            .map(|scheme| format!("`{scheme}:` links"))
            .chain(
                self.file_types
                    .keys()
                    .map(|file_type| format!("`.{}` files", file_type.extension())),
            )
            .collect();
        if opens.is_empty() {
            return Ok(());
        }
        Err(BuildError::invalid_config(
            "features",
            format!(
                "the application opens {} on {target}, and is built without flui's \
                 `single-instance` feature, so each one it is launched with would start a \
                 second process; add `features = [\"single-instance\"]` to the `flui` \
                 dependency in Cargo.toml",
                opens.join(", ")
            ),
        ))
    }

    /// Every Android permission declared, in order, with the crates that ask
    /// for it.
    pub(crate) fn android_permissions(
        &self,
    ) -> impl Iterator<Item = (&AndroidPermission, &BTreeSet<String>)> {
        self.android_permissions.iter()
    }

    /// Every dex the linked crates ship, in the order the APK numbers them
    /// (`classes.dex`, `classes2.dex`, …), with the crate that ships it.
    pub(crate) fn android_dex(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.android_dex
            .iter()
            .map(|(crate_name, path)| (crate_name.as_str(), path.as_path()))
    }

    /// Every directory of Java sources the linked crates ship, in order, with
    /// the crate that ships it.
    pub(crate) fn android_java(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.android_java
            .iter()
            .map(|(crate_name, path)| (crate_name.as_str(), path.as_path()))
    }

    /// Every R8 rules file the linked crates ship, in order, with the crate
    /// that ships it.
    pub(crate) fn android_proguard(&self) -> impl Iterator<Item = (&str, &Path)> {
        self.android_proguard
            .iter()
            .map(|(crate_name, path)| (crate_name.as_str(), path.as_path()))
    }

    /// Every Android content provider declared, in order of its authority
    /// suffix, with its class and the crates that declare it.
    pub(crate) fn android_providers(
        &self,
    ) -> impl Iterator<Item = (&AuthoritySuffix, &JavaClassName, &BTreeSet<String>)> {
        self.android_providers
            .iter()
            .map(|(authority, provider)| (authority, &provider.class, &provider.crates))
    }

    /// Every required-reason API category declared, in order, with each of
    /// its reasons and the crates that give it.
    pub(crate) fn apple_accessed_apis(
        &self,
    ) -> impl Iterator<Item = (PrivacyCategory, &BTreeMap<PrivacyReason, BTreeSet<String>>)> {
        self.apple_accessed_apis
            .iter()
            .map(|(category, reasons)| (*category, reasons))
    }
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;
    use std::path::Path;

    use super::{AndroidPermission, Build, BuiltPackage, Declarations, PrivacyReason, Selection};

    /// A fixture project: `members` written as `(directory, Cargo.toml)`
    /// under one temporary directory, with an empty `src/lib.rs` each.
    fn fixture(members: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("a temporary directory");
        for (name, manifest) in members {
            let crate_dir = dir.path().join(name);
            std::fs::create_dir_all(crate_dir.join("src")).expect("the crate directory");
            std::fs::write(crate_dir.join("Cargo.toml"), manifest).expect("the manifest");
            std::fs::write(crate_dir.join("src").join("lib.rs"), "").expect("the source");
        }
        dir
    }

    /// A crate's manifest; `rest` follows its `[package]` table.
    fn manifest(name: &str, rest: &str) -> String {
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{rest}")
    }

    fn permissions(declarations: &Declarations) -> Vec<(String, Vec<String>)> {
        declarations
            .android_permissions()
            .map(|(permission, crates)| {
                (
                    permission.as_str().to_owned(),
                    crates.iter().cloned().collect(),
                )
            })
            .collect()
    }

    /// Each provider as (authority suffix, class, declaring crates).
    fn providers(declarations: &Declarations) -> Vec<(String, String, Vec<String>)> {
        declarations
            .android_providers()
            .map(|(authority, class, crates)| {
                (
                    authority.to_string(),
                    class.to_string(),
                    crates.iter().cloned().collect(),
                )
            })
            .collect()
    }

    /// The entries of a crate's manifest that declare each
    /// `(class, authority)` of `declared` as a provider under `table` of its
    /// `[package.metadata.flui.declares]`, such as `android` or
    /// `features.extra.android`.
    fn provider_entries(table: &str, declared: &[(&str, &str)]) -> String {
        let mut entries = String::new();
        for (class, authority) in declared {
            writeln!(
                entries,
                "[[package.metadata.flui.declares.{table}.providers]]\nclass = \"{class}\"\n\
                 authority = \"{authority}\""
            )
            .expect("BUG: writing to a String cannot fail");
        }
        entries
    }

    type Reasons = Vec<(String, Vec<String>)>;

    fn accessed_apis(declarations: &Declarations) -> Vec<(&'static str, Reasons)> {
        declarations
            .apple_accessed_apis()
            .map(|(category, reasons)| {
                (
                    category.as_str(),
                    reasons
                        .iter()
                        .map(|(reason, crates)| {
                            (reason.as_str().to_owned(), crates.iter().cloned().collect())
                        })
                        .collect(),
                )
            })
            .collect()
    }

    fn collect(app: &Path, target: &str) -> Result<Declarations, String> {
        Declarations::collect(Build::at(app), &[target]).map_err(|error| error.to_string())
    }

    /// A crate's own declarations reach the application through any depth
    /// of dependency; a feature's part counts only when the build enables the
    /// feature; a dependency only another target links contributes nothing;
    /// each permission lists every crate that asks for it. What the artifact
    /// does not link declares nothing: a dev-dependency and the feature it
    /// turns on, a build script's dependency, a procedural macro and the
    /// feature its own copy of a crate turns on. An example links its
    /// package's dev-dependencies, so for its build they count.
    #[test]
    fn declarations_are_joined_over_the_graph_the_target_links() {
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[workspace]\n[dependencies]\nmiddle = { path = \"../middle\" }\n\
                     http_lib = { path = \"../http_lib\", features = [\"http\"] }\n\
                     quiet = { path = \"../quiet\" }\n\
                     macros = { path = \"../macros\" }\n\
                     [target.'cfg(target_os = \"linux\")'.dependencies]\n\
                     linux_only = { path = \"../linux_only\" }\n\
                     [dev-dependencies]\n\
                     http_lib = { path = \"../http_lib\", features = [\"camera\"] }\n\
                     checker = { path = \"../checker\" }\n\
                     [build-dependencies]\nscripted = { path = \"../scripted\" }\n",
                ),
            ),
            (
                "macros",
                &manifest(
                    "macros",
                    "[lib]\nproc-macro = true\n[dependencies]\n\
                     http_lib = { path = \"../http_lib\", features = [\"location\"] }\n\
                     [package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.android]\n\
                     permissions = [\"android.permission.BLUETOOTH\"]\n",
                ),
            ),
            (
                "checker",
                &manifest(
                    "checker",
                    "[package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.android]\n\
                     permissions = [\"android.permission.READ_CALENDAR\"]\n",
                ),
            ),
            (
                "scripted",
                &manifest(
                    "scripted",
                    "[package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.android]\n\
                     permissions = [\"android.permission.RECORD_AUDIO\"]\n",
                ),
            ),
            (
                "middle",
                &manifest("middle", "[dependencies]\nleaf = { path = \"../leaf\" }\n"),
            ),
            (
                "leaf",
                &manifest(
                    "leaf",
                    "[package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.android]\n\
                     permissions = [\"android.permission.VIBRATE\"]\n\
                     [[package.metadata.flui.declares.apple.privacy.accessed-apis]]\n\
                     category = \"NSPrivacyAccessedAPICategoryFileTimestamp\"\n\
                     reasons = [\"C617.1\"]\n",
                ),
            ),
            (
                "http_lib",
                &manifest(
                    "http_lib",
                    "[features]\nhttp = []\ncamera = []\nlocation = []\n\
                     [package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.android]\n\
                     permissions = [\"android.permission.VIBRATE\"]\n\
                     [package.metadata.flui.declares.features.location.android]\n\
                     permissions = [\"android.permission.ACCESS_FINE_LOCATION\"]\n\
                     [package.metadata.flui.declares.features.http.android]\n\
                     permissions = [\"android.permission.INTERNET\"]\n\
                     [[package.metadata.flui.declares.features.http.apple.privacy.accessed-apis]]\n\
                     category = \"NSPrivacyAccessedAPICategoryFileTimestamp\"\n\
                     reasons = [\"0A2A.1\", \"C617.1\"]\n\
                     [package.metadata.flui.declares.features.camera.android]\n\
                     permissions = [\"android.permission.CAMERA\"]\n\
                     [[package.metadata.flui.declares.features.camera.apple.privacy.accessed-apis]]\n\
                     category = \"NSPrivacyAccessedAPICategoryUserDefaults\"\n\
                     reasons = [\"CA92.1\"]\n",
                ),
            ),
            ("quiet", &manifest("quiet", "")),
            (
                "linux_only",
                &manifest(
                    "linux_only",
                    "[package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.android]\n\
                     permissions = [\"android.permission.READ_CONTACTS\"]\n",
                ),
            ),
        ]);
        let app = project.path().join("app");
        let android = collect(&app, "aarch64-linux-android").expect("declarations");
        assert_eq!(
            permissions(&android),
            [
                (
                    "android.permission.INTERNET".to_owned(),
                    vec!["http_lib".to_owned()]
                ),
                (
                    "android.permission.VIBRATE".to_owned(),
                    vec!["http_lib".to_owned(), "leaf".to_owned()]
                ),
            ]
        );
        let example = Declarations::collect(
            Build::at(&app).selecting(Selection::Example("app")),
            &["aarch64-linux-android"],
        )
        .expect("declarations");
        assert_eq!(
            permissions(&example),
            [
                (
                    "android.permission.CAMERA".to_owned(),
                    vec!["http_lib".to_owned()]
                ),
                (
                    "android.permission.INTERNET".to_owned(),
                    vec!["http_lib".to_owned()]
                ),
                (
                    "android.permission.READ_CALENDAR".to_owned(),
                    vec!["checker".to_owned()]
                ),
                (
                    "android.permission.VIBRATE".to_owned(),
                    vec!["http_lib".to_owned(), "leaf".to_owned()]
                ),
            ],
            "an example links its package's dev-dependencies"
        );
        let ios = collect(&app, "aarch64-apple-ios").expect("declarations");
        assert_eq!(
            accessed_apis(&ios),
            [(
                "NSPrivacyAccessedAPICategoryFileTimestamp",
                vec![
                    ("0A2A.1".to_owned(), vec!["http_lib".to_owned()]),
                    (
                        "C617.1".to_owned(),
                        vec!["http_lib".to_owned(), "leaf".to_owned()]
                    ),
                ]
            )]
        );
        let linux = collect(&app, "x86_64-unknown-linux-gnu").expect("declarations");
        assert!(
            permissions(&linux)
                .iter()
                .any(|(permission, _)| permission == "android.permission.READ_CONTACTS"),
            "a dependency the target links contributes: {linux:?}"
        );
    }

    /// A Linux or Windows build of an application that opens a scheme or a
    /// file type is refused unless the build's own graph links `flui-native`
    /// with `single-instance` (a dev-dependency, unless an example is built, or a
    /// build script's dependency
    /// that turns it on does not count); an application that opens nothing,
    /// and every other target, builds.
    #[test]
    fn a_desktop_that_opens_links_needs_one_instance() {
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[workspace]\n[features]\none = [\"flui/single-instance\"]\n\
                     [dependencies]\nflui = { path = \"../flui\" }\n\
                     [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n\
                     [[package.metadata.flui.declares.file-types]]\n\
                     extension = \"note\"\nmime = \"application/x-notes-note\"\nname = \"Note\"\n",
                ),
            ),
            (
                "tested",
                &manifest(
                    "tested",
                    "[workspace]\n[dependencies]\nflui = { path = \"../flui\" }\n\
                     [dev-dependencies]\n\
                     flui = { path = \"../flui\", features = [\"single-instance\"] }\n\
                     [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n",
                ),
            ),
            (
                "scripted",
                &manifest(
                    "scripted",
                    "[workspace]\n[dependencies]\nflui = { path = \"../flui\" }\n\
                     [build-dependencies]\n\
                     flui = { path = \"../flui\", features = [\"single-instance\"] }\n\
                     [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n",
                ),
            ),
            (
                "quiet",
                &manifest(
                    "quiet",
                    "[workspace]\n[dependencies]\nflui = { path = \"../flui\" }\n",
                ),
            ),
            (
                "flui",
                &manifest(
                    "flui",
                    "[features]\nsingle-instance = [\"flui-native/single-instance\"]\n\
                     [dependencies]\nflui-native = { path = \"../flui-native\" }\n",
                ),
            ),
            (
                "flui-native",
                &manifest("flui-native", "[features]\nsingle-instance = []\n"),
            ),
        ]);
        let app = project.path().join("app");
        std::fs::write(project.path().join("scripted/build.rs"), "fn main() {}\n")
            .expect("the build script");
        let mut failures = Vec::new();
        for target in [
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
            "x86_64-pc-windows-msvc",
            "aarch64-linux-android",
            "aarch64-apple-darwin",
            "wasm32-unknown-unknown",
        ] {
            let desktop = (!target.contains("android") && target.contains("-linux-"))
                || target.contains("-windows-");
            let off = Declarations::collect(Build::at(&app), &[target])
                .expect("declarations")
                .require_one_instance(target)
                .map_err(|error| error.to_string());
            let refused = off.as_ref().is_err_and(|error| {
                error.contains("`notes:` links, `.note` files")
                    && error.contains("features = [\"single-instance\"]")
            });
            if refused != desktop {
                failures.push(format!("{target} without the feature: {off:?}"));
            }
            let on =
                Declarations::collect(Build::at(&app).features(&["one".to_owned()]), &[target])
                    .expect("declarations")
                    .require_one_instance(target);
            // As an artifact is read whose target requires the feature.
            let package = BuiltPackage {
                name: "app".to_owned(),
                version: "0.1.0".to_owned(),
                links_dev_dependencies: false,
                required_features: vec!["one".to_owned()],
            };
            let built = Declarations::collect(
                Build::at(&app).of_built(Some(&package)).features(&[]),
                &[target],
            )
            .expect("declarations")
            .require_one_instance(target);
            if built.is_err() {
                failures.push(format!(
                    "{target} whose target requires the feature: {built:?}"
                ));
            }
            if on.is_err() {
                failures.push(format!("{target} with the feature: {on:?}"));
            }
            let tested =
                Declarations::collect(Build::at(&project.path().join("tested")), &[target])
                    .expect("declarations")
                    .require_one_instance(target);
            if tested.is_err() != desktop {
                failures.push(format!(
                    "{target} with the feature on a dev-dependency only: {tested:?}"
                ));
            }
            // An example links the package's dev-dependencies, so their
            // feature counts for it.
            let example = Declarations::collect(
                Build::at(&project.path().join("tested")).selecting(Selection::Example("tested")),
                &[target],
            )
            .expect("declarations")
            .require_one_instance(target);
            if example.is_err() {
                failures.push(format!(
                    "{target}, an example that links the dev-dependency's feature: {example:?}"
                ));
            }
            let scripted =
                Declarations::collect(Build::at(&project.path().join("scripted")), &[target])
                    .expect("declarations")
                    .require_one_instance(target);
            if scripted.is_err() != desktop {
                failures.push(format!(
                    "{target} with the feature on a build-dependency only: {scripted:?}"
                ));
            }
            let quiet = Declarations::collect(Build::at(&project.path().join("quiet")), &[target])
                .expect("declarations")
                .require_one_instance(target);
            if quiet.is_err() {
                failures.push(format!("{target} opening nothing: {quiet:?}"));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    /// In a workspace of several applications, the build of one member is
    /// read alone: the member that opens `notes:` links and links one
    /// instance builds although the default member does not link it, and a
    /// member that opens nothing is not refused for its sibling's scheme.
    #[test]
    fn a_workspace_member_is_read_without_its_siblings() {
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[dependencies]\nflui = { path = \"../flui\", features = [\"single-instance\"] }\n\
                     [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n",
                ),
            ),
            (
                "plain",
                &manifest("plain", "[dependencies]\nflui = { path = \"../flui\" }\n"),
            ),
            (
                "flui",
                &manifest(
                    "flui",
                    "[features]\nsingle-instance = [\"flui-native/single-instance\"]\n\
                     [dependencies]\nflui-native = { path = \"../flui-native\" }\n",
                ),
            ),
            (
                "flui-native",
                &manifest("flui-native", "[features]\nsingle-instance = []\n"),
            ),
        ]);
        std::fs::write(
            project.path().join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"app\", \"plain\"]\n\
             default-members = [\"plain\"]\n",
        )
        .expect("the workspace manifest");
        let target = "x86_64-unknown-linux-gnu";
        let schemes = |declarations: &Declarations| {
            declarations
                .url_schemes()
                .map(|(scheme, _)| scheme.to_string())
                .collect::<Vec<String>>()
        };
        let member = |name: &str| {
            Declarations::collect(
                Build::at(project.path()).selecting(Selection::Package(name)),
                &[target],
            )
        };
        let missing = member("absent")
            .map(|_| ())
            .map_err(|error| error.to_string());
        assert!(
            missing
                .as_ref()
                .is_err_and(|error| error.contains("no member named `absent`")),
            "{missing:?}"
        );
        let member = |name: &str| member(name).expect("declarations");
        let app = member("app");
        assert_eq!(schemes(&app), ["notes"], "the member's own scheme");
        app.require_one_instance(target)
            .expect("the member links one instance");
        let plain = member("plain");
        assert!(schemes(&plain).is_empty(), "no sibling's scheme");
        plain
            .require_one_instance(target)
            .expect("a member that opens nothing builds");
    }

    /// The default selection (`flui doctor`) reads
    /// what plain `cargo build` compiles where it runs: a member that opens
    /// nothing passes the one-instance check beside a sibling that opens
    /// `notes:` links without one instance, as does the root whose default
    /// member it is, while the sibling itself is refused; at a root that is a
    /// package itself, its default member, not the root package.
    #[test]
    fn the_default_selection_is_what_cargo_builds_there() {
        let project = fixture(&[
            (
                "notes",
                &manifest(
                    "notes",
                    "[dependencies]\nflui = { path = \"../flui\" }\n\
                     [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n",
                ),
            ),
            (
                "plain",
                &manifest("plain", "[dependencies]\nflui = { path = \"../flui\" }\n"),
            ),
            (
                "flui",
                &manifest(
                    "flui",
                    "[features]\nsingle-instance = [\"flui-native/single-instance\"]\n\
                     [dependencies]\nflui-native = { path = \"../flui-native\" }\n",
                ),
            ),
            (
                "flui-native",
                &manifest("flui-native", "[features]\nsingle-instance = []\n"),
            ),
        ]);
        std::fs::write(
            project.path().join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"notes\", \"plain\"]\n\
             default-members = [\"plain\"]\n",
        )
        .expect("the workspace manifest");
        let target = "x86_64-unknown-linux-gnu";
        let run = |dir: &Path| {
            Declarations::collect(Build::at(dir), &[target])
                .expect("declarations")
                .require_one_instance(target)
                .map_err(|error| error.to_string())
        };
        run(&project.path().join("plain")).expect("the member that opens nothing runs");
        run(project.path()).expect("the default member runs from the root");
        let refused = run(&project.path().join("notes"));
        assert!(
            refused
                .as_ref()
                .is_err_and(|error| error.contains("single-instance")),
            "{refused:?}"
        );

        // A root that is a package itself: cargo still builds the default
        // member there, and the package of the directory inside a member.
        std::fs::create_dir_all(project.path().join("src")).expect("the root's sources");
        std::fs::write(project.path().join("src").join("lib.rs"), "").expect("the root's source");
        std::fs::write(
            project.path().join("Cargo.toml"),
            manifest(
                "shell",
                "[workspace]\nresolver = \"3\"\nmembers = [\"notes\", \"plain\"]\n\
                 default-members = [\"notes\"]\n",
            ),
        )
        .expect("the root package's manifest");
        let refused = run(project.path());
        assert!(
            refused
                .as_ref()
                .is_err_and(|error| error.contains("single-instance")),
            "the root reads its default member, not the root package: {refused:?}"
        );
        run(&project.path().join("plain")).expect("a member is read where it is built");
    }

    /// A dependency may carry the application's name: the build is asked
    /// for by the application's id, which the dependency's does not match,
    /// and each declares its own part.
    #[test]
    fn a_dependency_may_share_the_applications_name() {
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "notes",
                    "[workspace]\n[dependencies]\nengine = { path = \"../engine\" }\n\
                     [package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.android]\n\
                     permissions = [\"android.permission.INTERNET\"]\n",
                ),
            ),
            (
                "engine",
                &manifest("engine", "[dependencies]\nnotes = { path = \"../old\" }\n"),
            ),
            (
                "old",
                "[package]\nname = \"notes\"\nversion = \"0.2.0\"\nedition = \"2024\"\n\
                 [package.metadata.flui.declares]\nschema = 1\n\
                 [package.metadata.flui.declares.android]\n\
                 permissions = [\"android.permission.VIBRATE\"]\n",
            ),
        ]);
        let app = project.path().join("app");
        let both = [
            (
                "android.permission.INTERNET".to_owned(),
                vec!["notes".to_owned()],
            ),
            (
                "android.permission.VIBRATE".to_owned(),
                vec!["notes".to_owned()],
            ),
        ];
        for selection in [Selection::Default, Selection::Package("notes")] {
            let declarations = Declarations::collect(
                Build::at(&app).selecting(selection),
                &["aarch64-linux-android"],
            )
            .map_err(|error| error.to_string());
            assert_eq!(
                declarations.as_ref().map(permissions),
                Ok(both.to_vec()),
                "{selection:?}"
            );
        }
    }

    /// A feature the build turns on beyond the defaults, as `flui run --agent`
    /// turns on `flui/driver`, brings in what it enables, named by the
    /// application's feature or by the dependency's.
    #[test]
    fn what_the_application_opens_is_joined_over_the_graph() {
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[workspace]\n[dependencies]\nviewer = { path = \"../viewer\", features = \
                     [\"notes\"] }\n\
                     [package.metadata.flui.declares]\nschema = 3\n\
                     url-schemes = [\"Notes\", \"notes\", \"notes-beta\"]\n\
                     associated-domains = [\"notes.example.com\"]\n",
                ),
            ),
            (
                "viewer",
                &manifest(
                    "viewer",
                    "[features]\nnotes = []\nsketch = []\n\
                     [package.metadata.flui.declares]\nschema = 3\n\
                     [[package.metadata.flui.declares.features.notes.file-types]]\n\
                     extension = \"note\"\nmime = \"application/x-notes-note\"\nname = \"Note\"\n\
                     [[package.metadata.flui.declares.features.sketch.file-types]]\n\
                     extension = \"sketch\"\nmime = \"image/x-sketch\"\nname = \"Sketch\"\n",
                ),
            ),
        ]);
        let declarations =
            collect(&project.path().join("app"), "aarch64-linux-android").expect("declarations");
        let schemes: Vec<(String, Vec<String>)> = declarations
            .url_schemes()
            .map(|(scheme, crates)| (scheme.to_string(), crates.iter().cloned().collect()))
            .collect();
        assert_eq!(
            schemes,
            [
                ("notes".to_owned(), vec!["app".to_owned()]),
                ("notes-beta".to_owned(), vec!["app".to_owned()]),
            ],
            "a scheme compares without regard to case"
        );
        let domains: Vec<String> = declarations
            .associated_domains()
            .map(|(domain, _)| domain.to_string())
            .collect();
        assert_eq!(domains, ["notes.example.com"]);
        let file_types: Vec<(&str, &str, Vec<String>)> = declarations
            .file_types()
            .map(|(file_type, crates)| {
                (
                    file_type.extension(),
                    file_type.mime(),
                    crates.iter().cloned().collect(),
                )
            })
            .collect();
        assert_eq!(
            file_types,
            [(
                "note",
                "application/x-notes-note",
                vec!["viewer".to_owned()]
            )],
            "a dependency's file type, and only the enabled feature's"
        );
    }

    /// The links an application opens are declared by the application, the
    /// package the build compiles: `#[flui::main]` carries its lists into
    /// the run, which opens only those. A dependency that declares a scheme,
    /// even under a feature the build leaves off, is refused by name. The
    /// package built stays the application when a crate of its build depends
    /// on it, as an example's dev-dependency may; the build of a test crate
    /// that reaches it only as a dev-dependency opens none of its links. A
    /// workspace root whose default members are several applications selects
    /// none of them: one application's manifests do not join another's
    /// declarations, so the build names the one it is for.
    #[test]
    fn only_the_application_declares_the_links_it_opens() {
        let dependency = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[workspace]\n[dependencies]\nviewer = { path = \"../viewer\" }\n",
                ),
            ),
            (
                "viewer",
                &manifest(
                    "viewer",
                    "[features]\nlinks = []\n\
                     [package.metadata.flui.declares]\nschema = 3\n\
                     [package.metadata.flui.declares.features.links]\n\
                     associated-domains = [\"viewer.example.com\"]\n",
                ),
            ),
        ]);
        let refused = collect(&dependency.path().join("app"), "aarch64-linux-android")
            .expect_err("a dependency's link declarations are refused");
        assert!(
            refused.contains("viewer's") && refused.contains("depend on viewer"),
            "{refused}"
        );

        let tested = fixture(&[
            (
                "checks",
                &manifest(
                    "checks",
                    "[dev-dependencies]\napp = { path = \"../app\" }\n",
                ),
            ),
            (
                "app",
                &manifest(
                    "app",
                    "[dev-dependencies]\nharness = { path = \"../harness\" }\n\
                     [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n",
                ),
            ),
            (
                "harness",
                &manifest("harness", "[dependencies]\napp = { path = \"../app\" }\n"),
            ),
        ]);
        std::fs::write(
            tested.path().join("Cargo.toml"),
            "[workspace]\nresolver = \"3\"\nmembers = [\"app\", \"checks\", \"harness\"]\n",
        )
        .expect("the workspace manifest");
        let schemes = |build: Build<'_>| -> Result<Vec<String>, String> {
            Declarations::collect(build, &["aarch64-linux-android"])
                .map(|declarations| {
                    declarations
                        .url_schemes()
                        .map(|(scheme, _)| scheme.to_string())
                        .collect()
                })
                .map_err(|error| error.to_string())
        };
        let app = tested.path().join("app");
        for build in [
            Build::at(&app),
            Build::at(tested.path()).selecting(Selection::Package("app")),
            Build::at(&app).selecting(Selection::Example("app")),
        ] {
            assert_eq!(
                schemes(build),
                Ok(vec!["notes".to_owned()]),
                "the package built declares its links: {build:?}"
            );
        }
        assert_eq!(
            schemes(Build::at(&tested.path().join("checks"))),
            Ok(Vec::new()),
            "a dev-dependency is not linked, so its links are not the build's"
        );
        let several = schemes(Build::at(tested.path()));
        assert!(
            several
                .as_ref()
                .is_err_and(|error| error.contains("cargo builds `app`, `checks`, `harness` here")),
            "{several:?}"
        );
    }

    #[test]
    fn the_features_a_build_turns_on_count() {
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[workspace]\n[features]\nextra = [\"lib/extra\"]\n\
                     [dependencies]\nlib = { path = \"../lib\" }\n",
                ),
            ),
            (
                "lib",
                &manifest(
                    "lib",
                    "[features]\nextra = []\n\
                     [package.metadata.flui.declares]\nschema = 1\n\
                     [package.metadata.flui.declares.features.extra.android]\n\
                     permissions = [\"android.permission.INTERNET\"]\n",
                ),
            ),
        ]);
        let app = project.path().join("app");
        let target = ["aarch64-linux-android"];
        let internet = vec![(
            "android.permission.INTERNET".to_owned(),
            vec!["lib".to_owned()],
        )];
        let defaults = Declarations::collect(Build::at(&app), &target).expect("declarations");
        assert_eq!(permissions(&defaults), []);
        for features in [["extra".to_owned()], ["lib/extra".to_owned()]] {
            let on = Declarations::collect(Build::at(&app).features(&features), &target)
                .expect("declarations");
            assert_eq!(permissions(&on), internet, "{features:?}");
        }
    }

    /// Each crate's dex, Java sources and R8 rules reach the build resolved
    /// under that crate's own directory, in crate order (the order of
    /// `classes.dex`, `classes2.dex`, …); a feature's dex counts only when
    /// the graph enables the feature.
    #[test]
    fn a_crates_android_code_resolves_under_the_crate() {
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[workspace]\n[dependencies]\nzeta = { path = \"../zeta\" }\n\
                     alpha = { path = \"../alpha\" }\n",
                ),
            ),
            (
                "zeta",
                &manifest(
                    "zeta",
                    "[package.metadata.flui.declares]\nschema = 2\n\
                     [package.metadata.flui.declares.android]\n\
                     dex = \"android/classes.dex\"\njava = \"android/java\"\n\
                     proguard = \"android/proguard-rules.pro\"\n",
                ),
            ),
            (
                "alpha",
                &manifest(
                    "alpha",
                    "[features]\nextra = []\n\
                     [package.metadata.flui.declares]\nschema = 2\n\
                     [package.metadata.flui.declares.android]\n\
                     dex = \"android/classes.dex\"\n\
                     [package.metadata.flui.declares.features.extra.android]\n\
                     dex = \"android/missing.dex\"\n",
                ),
            ),
        ]);
        for (path, directory) in [
            ("zeta/android/classes.dex", false),
            ("zeta/android/java", true),
            ("zeta/android/proguard-rules.pro", false),
            ("alpha/android/classes.dex", false),
        ] {
            let path = project.path().join(path);
            if directory {
                std::fs::create_dir_all(&path).expect("the directory");
            } else {
                std::fs::create_dir_all(path.parent().expect("a parent")).expect("the directory");
                std::fs::write(&path, b"dex\n035\0").expect("the dex");
            }
        }
        let android =
            collect(&project.path().join("app"), "aarch64-linux-android").expect("declarations");
        let relative = |entries: Vec<(&str, &Path)>| -> Vec<(String, std::path::PathBuf)> {
            entries
                .into_iter()
                .map(|(crate_name, path)| {
                    let path = path.canonicalize().expect("a declared path exists");
                    let root = project.path().canonicalize().expect("the project");
                    (
                        crate_name.to_owned(),
                        path.strip_prefix(root)
                            .expect("under the project")
                            .to_path_buf(),
                    )
                })
                .collect()
        };
        assert_eq!(
            relative(android.android_dex().collect()),
            [
                (
                    "alpha".to_owned(),
                    Path::new("alpha/android/classes.dex").to_path_buf()
                ),
                (
                    "zeta".to_owned(),
                    Path::new("zeta/android/classes.dex").to_path_buf()
                ),
            ]
        );
        assert_eq!(
            relative(android.android_java().collect()),
            [(
                "zeta".to_owned(),
                Path::new("zeta/android/java").to_path_buf()
            )]
        );
        assert_eq!(
            relative(android.android_proguard().collect()),
            [(
                "zeta".to_owned(),
                Path::new("zeta/android/proguard-rules.pro").to_path_buf()
            )]
        );
    }

    /// A content provider joins by its authority suffix: a feature's counts
    /// only while the build enables the feature, and one (class, suffix)
    /// pair declared by a crate and its feature, or by two crates, is one
    /// provider with every declarer.
    #[test]
    fn a_provider_is_joined_by_its_authority() {
        let header = "[package.metadata.flui.declares]\nschema = 4\n";
        let documents = ("dev.docs.Documents", "docs.files");
        let project = fixture(&[
            (
                "app",
                &manifest(
                    "app",
                    "[workspace]\n[features]\nextra = [\"docs/extra\"]\n\
                     [dependencies]\ndocs = { path = \"../docs\" }\n\
                     mirror = { path = \"../mirror\" }\n",
                ),
            ),
            (
                "docs",
                &manifest(
                    "docs",
                    &format!(
                        "[features]\nextra = []\n{header}{}{}",
                        provider_entries("android", &[documents]),
                        provider_entries(
                            "features.extra.android",
                            &[documents, ("dev.docs.Extra", "docs.extra")]
                        ),
                    ),
                ),
            ),
            (
                "mirror",
                &manifest(
                    "mirror",
                    &format!("{header}{}", provider_entries("android", &[documents])),
                ),
            ),
        ]);
        let app = project.path().join("app");
        let target = ["aarch64-linux-android"];
        let files = (
            "docs.files".to_owned(),
            "dev.docs.Documents".to_owned(),
            vec!["docs".to_owned(), "mirror".to_owned()],
        );
        let defaults = Declarations::collect(Build::at(&app), &target).expect("declarations");
        assert_eq!(providers(&defaults), std::slice::from_ref(&files));
        let extra = Declarations::collect(Build::at(&app).features(&["extra".to_owned()]), &target)
            .expect("declarations");
        assert_eq!(
            providers(&extra),
            [
                (
                    "docs.extra".to_owned(),
                    "dev.docs.Extra".to_owned(),
                    vec!["docs".to_owned()]
                ),
                files,
            ]
        );
    }

    /// Android registers one provider per authority and the manifest merger
    /// one element per class: two crates giving one suffix two classes, or
    /// one class two suffixes, are refused naming both crates, as are two
    /// targets of one build that disagree.
    #[test]
    fn a_provider_authority_has_one_class() {
        let header = "[package.metadata.flui.declares]\nschema = 4\n";
        for (beta, expected) in [
            (
                ("dev.beta.Shared", "shared"),
                "beta's [package.metadata.flui.declares]': declares dev.beta.Shared as the \
                 provider of `shared`, and alpha declares dev.alpha.Shared as it",
            ),
            (
                ("dev.alpha.Shared", "other"),
                "beta's [package.metadata.flui.declares]': declares dev.alpha.Shared as the \
                 provider of `other`, and alpha declares it as the provider of `shared`",
            ),
        ] {
            let project = fixture(&[
                (
                    "app",
                    &manifest(
                        "app",
                        "[workspace]\n[dependencies]\nalpha = { path = \"../alpha\" }\n\
                         beta = { path = \"../beta\" }\n",
                    ),
                ),
                (
                    "alpha",
                    &manifest(
                        "alpha",
                        &format!(
                            "{header}{}",
                            provider_entries("android", &[("dev.alpha.Shared", "shared")])
                        ),
                    ),
                ),
                (
                    "beta",
                    &manifest(
                        "beta",
                        &format!("{header}{}", provider_entries("android", &[beta])),
                    ),
                ),
            ]);
            let refused = collect(&project.path().join("app"), "aarch64-linux-android")
                .expect_err("one authority, two classes");
            assert!(refused.contains(expected), "{refused}");
        }

        let provider = |crate_name: &str, class: &str| {
            Declarations::of_dependency_table(
                crate_name,
                &format!(
                    "schema = 4\n[[android.providers]]\nclass = \"{class}\"\n\
                     authority = \"shared\"\n"
                ),
            )
        };
        let mut joined = provider("alpha", "dev.alpha.Shared");
        let refused = joined
            .join(provider("beta", "dev.beta.Shared"))
            .expect_err("two classes for `shared`");
        assert!(
            refused.to_string().contains(
                "beta's [package.metadata.flui.declares]': declares dev.beta.Shared as the \
                 provider of `shared`, and alpha declares dev.alpha.Shared as it, for another \
                 target of the build"
            ),
            "{refused}"
        );
    }

    /// A malformed table is refused naming the crate and what is wrong: an
    /// unknown key, a missing or newer schema, a key newer than the schema
    /// the crate states, a path outside the crate or naming nothing, a feature
    /// the crate does not have, a permission that is not a name, a
    /// required-reason category Apple does not define, an accessed API without
    /// a reason or with a malformed one, a provider whose class is not a Java
    /// class name or whose authority suffix is malformed or too long.
    #[test]
    fn a_malformed_declaration_is_refused_by_crate() {
        let cases = [
            (
                "schema = 1\n[package.metadata.flui.declares.android]\npermission = [\"a.B\"]\n",
                "unknown field `permission`",
            ),
            (
                "schema = 1\n[package.metadata.flui.declares.ios]\nkeys = []\n",
                "unknown field `ios`",
            ),
            (
                "[package.metadata.flui.declares.android]\npermissions = [\"a.B\"]\n",
                "missing field `schema`",
            ),
            (
                "schema = 6\n",
                "states schema 6, and this flui-cli reads schema 1 to 5",
            ),
            (
                "schema = 2\nurl-schemes = [\"notes\"]\n",
                "which schema 3 introduced",
            ),
            (
                "schema = 3\nurl-schemes = [\"https\"]\n",
                "not the application's own scheme",
            ),
            (
                "schema = 3\nassociated-domains = [\"https://example.com\"]\n",
                "is not a domain",
            ),
            (
                "schema = 3\nurl_schemes = [\"notes\"]\n",
                "unknown field `url_schemes`",
            ),
            (
                "schema = 3\n[[package.metadata.flui.declares.file-types]]\nextension = \"note\"\n\
                 mime = \"text/plain\"\n\
                 name = \"Note\"\n[[package.metadata.flui.declares.file-types]]\n\
                 extension = \"note\"\nmime = \"text/x-note\"\n\
                 name = \"Note\"\n",
                "declares `.note` as text/x-note, and lib declares it as text/plain",
            ),
            ("schema = 0\n", "states schema 0"),
            (
                "schema = 1\n[package.metadata.flui.declares.android]\ndex = \"src/lib.rs\"\n",
                "declares android.dex, which schema 2 introduced",
            ),
            (
                "schema = 2\n[package.metadata.flui.declares.android]\n\
                 dex = \"../lib/src/lib.rs\"\n",
                "is not a path inside the crate",
            ),
            (
                "schema = 2\n[package.metadata.flui.declares.android]\ndex = \"classes.dex\"\n",
                "classes.dex is no file",
            ),
            (
                "schema = 2\n[package.metadata.flui.declares.android]\njava = \"src/lib.rs\"\n",
                "is no directory",
            ),
            (
                "schema = 1\n[package.metadata.flui.declares.features.camera.android]\n\
                 permissions = [\"a.B\"]\n",
                "feature `camera`, which lib does not have",
            ),
            (
                "schema = 1\n[package.metadata.flui.declares.android]\n\
                 permissions = [\"INTERNET\"]\n",
                "`INTERNET` is not a permission name",
            ),
            (
                "schema = 1\n[package.metadata.flui.declares.android]\n\
                 permissions = [\"a.b\\\"/><x a=\\\"\"]\n",
                "is not a permission name",
            ),
            (
                "schema = 1\n[[package.metadata.flui.declares.apple.privacy.accessed-apis]]\n\
                 category = \"NSPrivacyAccessedAPICategoryLocation\"\nreasons = [\"C617.1\"]\n",
                "unknown variant `NSPrivacyAccessedAPICategoryLocation`",
            ),
            (
                "schema = 1\n[[package.metadata.flui.declares.apple.privacy.accessed-apis]]\n\
                 category = \"NSPrivacyAccessedAPICategoryDiskSpace\"\nreasons = []\n",
                "NSPrivacyAccessedAPICategoryDiskSpace with no reasons",
            ),
            (
                "schema = 1\n[[package.metadata.flui.declares.apple.privacy.accessed-apis]]\n\
                 category = \"NSPrivacyAccessedAPICategoryDiskSpace\"\nreasons = [\"e174.1\"]\n",
                "`e174.1` is not an approved-reason code",
            ),
            (
                "schema = 1\n[package.metadata.flui.declares.apple.privacy]\naccessed_apis = []\n",
                "unknown field `accessed_apis`",
            ),
        ];
        // A provider, each value a TOML literal string so that it may hold `"`.
        let provider = |schema: u32, class: &str, authority: &str| {
            format!(
                "schema = {schema}\n[[package.metadata.flui.declares.android.providers]]\n\
                 class = '{class}'\nauthority = '{authority}'\n"
            )
        };
        const CLASS: &str = "dev.flui.system.FluiDocuments";
        const NOT_A_CLASS: &str = "is not a Java class name";
        const NOT_A_SUFFIX: &str = "is not a provider authority suffix";
        let over_long = format!("a{}", "0".repeat(64));
        let provider_cases = [
            (
                provider(3, CLASS, "flui.documents"),
                "declares android.providers, which schema 4 introduced; state `schema = 4`",
            ),
            (
                format!("{}exported = true\n", provider(4, CLASS, "flui.documents")),
                "unknown field `exported`",
            ),
            (provider(4, "FluiDocuments", "flui.documents"), NOT_A_CLASS),
            (provider(4, "dev..x", "flui.documents"), NOT_A_CLASS),
            (
                provider(4, "dev.flui.Flui Documents", "flui.documents"),
                NOT_A_CLASS,
            ),
            (provider(4, "dev.flui.\"x", "flui.documents"), NOT_A_CLASS),
            (provider(4, CLASS, ""), NOT_A_SUFFIX),
            (provider(4, CLASS, "Flui.documents"), NOT_A_SUFFIX),
            (provider(4, CLASS, "flui..documents"), NOT_A_SUFFIX),
            (provider(4, CLASS, "1flui"), NOT_A_SUFFIX),
            (provider(4, CLASS, "flui\".documents"), NOT_A_SUFFIX),
            (provider(4, CLASS, "flui/documents"), NOT_A_SUFFIX),
            (provider(4, CLASS, &over_long), NOT_A_SUFFIX),
        ];
        let mut failures = Vec::new();
        for (table, expected) in cases
            .into_iter()
            .map(|(table, expected)| (table.to_owned(), expected))
            .chain(provider_cases)
        {
            let project = fixture(&[(
                "lib",
                &manifest(
                    "lib",
                    &format!("[workspace]\n[package.metadata.flui.declares]\n{table}"),
                ),
            )]);
            match collect(&project.path().join("lib"), "aarch64-linux-android") {
                Err(error) if error.contains(expected) && error.contains("lib's") => {}
                other => failures.push(format!("{table:?}: {other:?}")),
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");
    }

    #[test]
    fn a_permission_is_a_dotted_java_name() {
        for (name, accepted) in [
            ("android.permission.INTERNET", true),
            ("com.example.permission.MAPS_RECEIVE", true),
            ("_a.b2", true),
            ("INTERNET", false),
            ("android..INTERNET", false),
            ("android.permission.", false),
            ("2d.permission", false),
            ("android.permission.INTER NET", false),
            ("android.permission.\"x", false),
        ] {
            assert_eq!(AndroidPermission::try_new(name).is_ok(), accepted, "{name}");
        }
    }

    #[test]
    fn a_privacy_reason_is_an_approved_reason_code() {
        for (code, accepted) in [
            ("C617.1", true),
            ("35F9.1", true),
            ("CA92.12", true),
            ("c617.1", false),
            ("C617", false),
            ("C617.", false),
            ("C61.1", false),
            ("C6177.1", false),
            ("G617.1", false),
            ("C617.1a", false),
        ] {
            assert_eq!(PrivacyReason::try_new(code).is_ok(), accepted, "{code}");
        }
    }

    /// Declarations joined across the targets of one build hold an extension
    /// under one MIME type, as one target's crates do: a crate whose feature
    /// for one target types `.note` differently from its feature for another
    /// is refused, naming both types, and the same type from two targets
    /// joins with both declarers kept.
    #[test]
    fn declarations_joined_across_targets_give_an_extension_one_type() {
        let file_type = |crate_name: &str, mime: &str| {
            Declarations::of_table(
                crate_name,
                &format!(
                    "schema = 3\n[[file-types]]\nextension = \"note\"\nmime = \"{mime}\"\n\
                     name = \"Note\"\n"
                ),
            )
        };
        let mut joined = file_type("notes", "text/x-note");
        let refused = joined
            .join(file_type("notes", "application/x-note"))
            .expect_err("two types for `.note`");
        assert!(
            refused.to_string().contains(
                "declares `.note` as application/x-note, and notes declares it as text/x-note, \
                 for another target of the build"
            ),
            "{refused}"
        );
        let mut joined = file_type("notes", "text/x-note");
        joined
            .join(file_type("sketch", "text/x-note"))
            .expect("one type for `.note`");
        let declarers: Vec<(&str, Vec<&str>)> = joined
            .file_types()
            .map(|(file_type, crates)| {
                (
                    file_type.mime(),
                    crates.iter().map(String::as_str).collect(),
                )
            })
            .collect();
        assert_eq!(declarers, [("text/x-note", vec!["notes", "sketch"])]);
    }

    #[test]
    fn windows_capabilities_validate_names_and_require_schema_5() {
        for (name, valid) in [
            ("internetClient", true),
            ("broadFileSystemAccess", true),
            ("webcam", true),
            ("bluetooth", true),
            ("", false),
            ("1internet", false),
            ("internet-client", false),
            ("internet.client", false),
            ("internet client", false),
        ] {
            assert_eq!(
                super::WindowsCapability::try_new(name).is_ok(),
                valid,
                "{name}"
            );
        }
        let too_long = "a".repeat(65);
        assert!(super::WindowsCapability::try_new(too_long).is_err());

        let mut decls = Declarations::default();
        let part = super::WindowsPart {
            capabilities: vec![super::WindowsCapability::try_new("internetClient").unwrap()],
            ..Default::default()
        };
        let refused = decls
            .add_windows("notes", 4, &part)
            .expect_err("schema 4 refuses windows capabilities");
        assert!(refused.to_string().contains("schema = 5"), "{refused}");

        decls
            .add_windows("notes", 5, &part)
            .expect("schema 5 accepts windows capabilities");
        let caps: Vec<&str> = decls
            .windows_capabilities()
            .map(|(cap, _)| cap.as_str())
            .collect();
        assert_eq!(caps, ["internetClient"]);
    }
}
