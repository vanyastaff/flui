//! The MSIX package `flui build windows --msix` makes: what Windows knows a
//! packaged application by (ADR-0307 §4).
//!
//! The package's identity comes from `flui.toml` ([`identity`]): its name
//! from `[app] id`, its version from `[app] version` and `[app] build`, its
//! publisher from `[signing.windows] publisher` ([`publisher`]), the subject
//! of the certificate that signs it. Without a publisher the package is a
//! test package, published by the organization ID Microsoft gives unsigned
//! packages, which `Add-AppxPackage -AllowUnsigned` installs:
//!
//! ```toml
//! [signing.windows]
//! publisher = "CN=Example Corp, O=Example Corp, C=US"
//! certificate = "keys/example.pfx"   # relative to flui.toml; or `thumbprint`
//! timestamp_url = "http://timestamp.digicert.com"   # optional
//! ```
//!
//! A `.pfx` certificate's password comes from [`CERTIFICATE_PASSWORD_ENV`];
//! no file carries it ([`signing`]).
//!
//! What the application opens reaches `AppxManifest.xml` ([`manifest`]) as
//! `uap:Protocol` and `uap:FileTypeAssociation` extensions, written from the
//! declarations of the crates the build links; a packaged process registers
//! nothing itself (`flui_native::associations::runs_packaged`). A file type
//! offers the application in "Open with" and leaves the extension's default
//! the user's (`desktop2:AllowSilentDefaultTakeOver`), the rule an
//! unpackaged registration follows.
//!
//! [`Plan::try_new`] makes, before the application compiles, every
//! refusal that depends on the project and the host: the identity, the
//! signing key, the packager and `signtool`, the logos, the assets, the
//! protocol names, and a directory at
//! `<output>/msix` the build did not make. After the compile only a tool's
//! own failure, or the file system's, remains. [`Plan::package`] stages
//! the layout under `<output>/msix/layout/` and packs it with the Windows
//! SDK's `makeappx` on a Windows host, or with `makemsix` (Microsoft's
//! msix-packaging tools) on any other ([`tools`]); it signs only on Windows,
//! with the SDK's `signtool`.

mod identity;
mod logo;
mod manifest;
mod publisher;
mod signing;
mod tools;

use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub(crate) use identity::Identity;
pub(crate) use logo::{Logo, LogoSource};
pub(crate) use signing::{CERTIFICATE_PASSWORD_ENV, WindowsSigning};
pub(crate) use tools::ToolSearch;

use self::identity::MAX_VERSION_PART;
use self::logo::LogoFile;
use self::manifest::{
    Capabilities, Extensions, MAX_PROTOCOL_CHARS, ManifestFacts, appx_manifest, oldest_build,
};
use self::signing::Signer;
use self::tools::Packager;
use crate::build::app_floor::AppFloorError;
use crate::build::app_version::AppVersionError;
use crate::build::assets::PackagedAsset;
use crate::build::error::{BuildError, BuildResult};
use crate::build::platform::Profile;
use crate::config::Project;
use crate::declarations::Declarations;

/// The directory under the output that the build owns: the marker, the
/// layout and the package while it is packed and signed.
const LAYOUT_DIR: &str = "msix";
/// The empty file that marks [`LAYOUT_DIR`] as the build's, so a build
/// replaces only a directory an earlier build made.
const LAYOUT_MARKER: &str = ".flui-msix-layout";
/// The directory under [`LAYOUT_DIR`] that is packed: the package's files.
const PACKAGE_CONTENT_DIR: &str = "layout";
/// The manifest's file name at the layout's root.
const MANIFEST_FILE: &str = "AppxManifest.xml";

/// What `flui.toml` decides of a package, checked: its identity and how it
/// is signed. `flui build windows --msix` and `flui doctor`'s
/// `project.windows-identity` both read a project through this.
#[derive(Debug, Clone)]
pub(crate) struct DeclaredPackage {
    identity: Identity,
    signer: Option<Signer>,
    shown_name: String,
    /// The languages it speaks, where it declares them.
    languages: Option<crate::languages::Languages>,
    oldest_build: u32,
    project_dir: PathBuf,
}

impl DeclaredPackage {
    /// The package `project` declares for the target `triple`, built with
    /// `profile`, on a host that is Windows when `windows_host`, `env`
    /// reading the environment.
    ///
    /// # Errors
    ///
    /// [`Error::Floor`] for a `[platforms]` table that states no floor and
    /// [`Error::FloorPart`] for one no package version holds,
    /// [`Error::Version`] for a release build of a pre-release without
    /// `[app] build`, the identity's refusals ([`Identity::try_new`]) and
    /// the signing key's ([`Signer::resolve`]).
    pub(crate) fn try_new(
        project: &Project,
        profile: Profile,
        triple: &str,
        windows_host: bool,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, Error> {
        let app = &project.config.app;
        let signing = project.config.signing.windows.as_ref();
        let numbers = app.version.package_numbers(app.build, profile)?;
        let identity = Identity::try_new(
            app.id.as_str(),
            numbers.msix_version,
            signing.and_then(|signing| signing.publisher.as_ref()),
            triple,
        )?;
        let oldest_build = oldest_build(project.config.platforms.floors()?.windows_build());
        if u64::from(oldest_build) > MAX_VERSION_PART {
            return Err(Error::FloorPart { min: oldest_build });
        }
        let signer = Signer::resolve(signing, &project.dir, windows_host, env)?;
        Ok(Self {
            identity,
            signer,
            shown_name: app.shown_name().to_owned(),
            languages: app.languages.clone(),
            oldest_build,
            project_dir: project.dir.clone(),
        })
    }

    /// The package's identity.
    #[must_use]
    pub(crate) fn identity(&self) -> &Identity {
        &self.identity
    }
}

/// An MSIX build of one project, every refusal the project or the host
/// decides already made.
#[derive(Debug, Clone)]
pub(crate) struct Plan {
    identity: Identity,
    shown_name: String,
    /// The languages it speaks, where it declares them.
    languages: Option<crate::languages::Languages>,
    oldest_build: u32,
    /// The signer and the `signtool` it runs.
    signing: Option<(Signer, PathBuf)>,
    packager: Packager,
    logos: Vec<LogoFile>,
    assets: Vec<PackagedAsset>,
    extensions: Extensions,
    capabilities: Capabilities,
    output_dir: PathBuf,
}

/// Whether a package an MSIX build wrote is signed, as the build reports it
/// in its text and in its `--json` result (`signing`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Signing {
    /// `signtool` signed it with the key `[signing.windows]` names.
    Signed,
    /// It names a publisher and is left for a Windows host to sign.
    Unsigned,
    /// It names no publisher: an unsigned test package, which
    /// `Add-AppxPackage -AllowUnsigned` installs.
    TestPackage,
}

impl std::fmt::Display for Signing {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Signed => "signed with signtool",
            Self::Unsigned => "unsigned",
            Self::TestPackage => "an unsigned test package",
        })
    }
}

/// A package an MSIX build wrote.
#[derive(Debug, Clone)]
pub(crate) struct Package {
    /// The `.msix` file.
    pub(crate) path: PathBuf,
    /// Its size in bytes.
    pub(crate) size_bytes: u64,
    /// Whether it is signed.
    pub(crate) signing: Signing,
    /// Where each logo came from.
    pub(crate) logos: Vec<(Logo, LogoSource)>,
}

impl Plan {
    /// The build of `declared`, opening what `declarations` say, into
    /// `output_dir`, with the tools `search` finds.
    ///
    /// # Errors
    ///
    /// [`Error::NoPackager`], [`Error::NoSigntool`] for a signed
    /// package, a logo's refusal ([`Error::Logo`]), an asset's, a URL
    /// scheme too long for a protocol's name ([`Error::ProtocolName`]),
    /// and [`Error::LayoutNotOurs`].
    pub(crate) fn try_new(
        declared: DeclaredPackage,
        declarations: &Declarations,
        output_dir: &Path,
        search: &ToolSearch,
    ) -> BuildResult<Self> {
        let packager = Packager::find(search).ok_or(Error::NoPackager)?;
        let signing = match declared.signer {
            Some(signer) => {
                let signtool = search
                    .windows_sdk_tool("signtool")
                    .ok_or(Error::NoSigntool)?;
                Some((signer, signtool))
            }
            None => None,
        };
        let logos = logo::read_logos(&declared.project_dir)?;
        let assets = crate::build::assets::of_project(&declared.project_dir)?;
        let extensions = Extensions::try_new(declarations)?;
        let capabilities = Capabilities::from_declarations(declarations);
        claim_layout_dir(&output_dir.join(LAYOUT_DIR))?;
        Ok(Self {
            identity: declared.identity,
            shown_name: declared.shown_name,
            languages: declared.languages,
            oldest_build: declared.oldest_build,
            signing,
            packager,
            logos,
            assets,
            extensions,
            capabilities,
            output_dir: output_dir.to_path_buf(),
        })
    }

    /// Stage the layout of `executable` under `<output>/msix/layout/`, pack
    /// it and, with a key, sign it under a temporary name in
    /// `<output>/msix/`, then move it over `<output>/<package file name>`.
    /// A failure leaves no file at that name but the one an earlier build
    /// put there.
    ///
    /// # Errors
    ///
    /// The layout's and the tools' failures.
    pub(crate) fn package(&self, executable: &Path) -> BuildResult<Package> {
        let manifest = appx_manifest(&ManifestFacts {
            identity: &self.identity,
            shown_name: &self.shown_name,
            executable: executable_name(executable)?,
            oldest_build: self.oldest_build,
            extensions: &self.extensions,
            capabilities: &self.capabilities,
            languages: self.languages.as_ref(),
        });
        let layout_dir = self.output_dir.join(LAYOUT_DIR);
        let content = stage(
            &layout_dir,
            executable,
            &self.assets,
            &manifest,
            &self.logos,
        )?;

        let file_name = self.identity.package_file_name();
        // Removed with what it holds on every exit before the move.
        let partial_dir = tempfile::Builder::new()
            .prefix("pack-")
            .tempdir_in(&layout_dir)?;
        let partial = partial_dir.path().join(&file_name);
        tools::pack(&self.packager, &content, &partial)?;
        if let Some((signer, signtool)) = &self.signing {
            tools::sign(signtool, signer, &partial)?;
        }
        let size_bytes = std::fs::metadata(&partial)?.len();
        let path = self.output_dir.join(file_name);
        std::fs::rename(&partial, &path)?;
        Ok(Package {
            path,
            size_bytes,
            signing: if self.signing.is_some() {
                Signing::Signed
            } else if self.identity.is_test_package() {
                Signing::TestPackage
            } else {
                Signing::Unsigned
            },
            logos: self
                .logos
                .iter()
                .map(|file| (file.logo, file.source))
                .collect(),
        })
    }
}

/// Refuse `layout_dir` unless it is absent or a directory holding
/// [`LAYOUT_MARKER`], which an earlier build made. Whether it exists.
fn claim_layout_dir(layout_dir: &Path) -> Result<bool, BuildError> {
    let ours = |metadata: &std::fs::Metadata| {
        metadata.is_dir()
            && std::fs::symlink_metadata(layout_dir.join(LAYOUT_MARKER))
                .is_ok_and(|marker| marker.is_file())
    };
    match std::fs::symlink_metadata(layout_dir) {
        Ok(metadata) if ours(&metadata) => Ok(true),
        Ok(_) => Err(Error::LayoutNotOurs {
            layout: layout_dir.to_path_buf(),
        }
        .into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// The file name of `executable`, which the manifest's `Executable` states
/// and the layout holds under the same name.
///
/// # Errors
///
/// [`BuildError::InvalidConfig`] for a path without a file name or with one
/// that is not UTF-8, which no manifest states as written.
fn executable_name(executable: &Path) -> BuildResult<&str> {
    let name = executable.file_name().ok_or_else(|| {
        BuildError::invalid_config(
            "artifacts.executable",
            format!("executable path {} has no file name", executable.display()),
        )
    })?;
    name.to_str().ok_or_else(|| {
        BuildError::invalid_config(
            "artifacts.executable",
            format!(
                "the executable's name {} is not UTF-8, which an MSIX manifest's `Executable` \
                 states",
                name.display()
            ),
        )
    })
}

/// Stage a package's files under `layout_dir`: [`LAYOUT_MARKER`] at its root,
/// and under [`PACKAGE_CONTENT_DIR`] the executable, `assets`, `manifest` as
/// `AppxManifest.xml` and `logos` under `Assets`. A directory an earlier
/// build made there is replaced; any other is refused and kept. Returns the
/// directory to pack.
///
/// `layout_dir` is made under a temporary name beside it, holding the
/// marker, and then moved into place, so no directory at `layout_dir` is
/// ever without the marker; a build that stops before the move leaves only
/// the temporary directory, which no later build reads.
///
/// # Errors
///
/// [`Error::LayoutNotOurs`], a name [`executable_name`] refuses, and the
/// failure to copy or write a file.
fn stage(
    layout_dir: &Path,
    executable: &Path,
    assets: &[PackagedAsset],
    manifest: &str,
    logos: &[LogoFile],
) -> BuildResult<PathBuf> {
    let executable_name = executable_name(executable)?;
    if claim_layout_dir(layout_dir)? {
        std::fs::remove_dir_all(layout_dir)?;
    }
    let parent = layout_dir.parent().ok_or_else(|| {
        BuildError::invalid_config(
            "output",
            format!("{} has no parent directory", layout_dir.display()),
        )
    })?;
    std::fs::create_dir_all(parent)?;
    // Removed with what it holds on every exit before the move.
    let claimed = tempfile::Builder::new()
        .prefix(".flui-msix-")
        .tempdir_in(parent)?;
    std::fs::write(claimed.path().join(LAYOUT_MARKER), b"")?;
    std::fs::rename(claimed.path(), layout_dir)?;
    // The directory is at `layout_dir` now; nothing is left to remove.
    let _moved: PathBuf = claimed.keep();
    let content = layout_dir.join(PACKAGE_CONTENT_DIR);
    let logo_dir = content.join(logo::LOGO_DIR);
    std::fs::create_dir_all(&logo_dir)?;
    std::fs::copy(executable, content.join(executable_name))?;
    std::fs::write(content.join(MANIFEST_FILE), manifest)?;
    for file in logos {
        std::fs::write(logo_dir.join(file.logo.file_name()), &file.bytes)?;
    }
    crate::build::assets::stage(assets, &content)?;
    Ok(content)
}

/// Why an MSIX package cannot be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub(crate) enum Error {
    /// `--msix` where the build runs without a `flui.toml`.
    #[error(
        "--msix packages the application flui.toml describes ([app] id and version), and {} \
         holds no flui.toml; build from the project's directory",
        .dir.display()
    )]
    NoProject { dir: PathBuf },
    /// A `[platforms]` table states no floor an application may have.
    #[error(transparent)]
    Floor(#[from] AppFloorError),
    /// The Windows floor is above what a package version holds.
    #[error(
        "flui.toml: [platforms.windows] min = {min} is above {MAX_VERSION_PART}, the largest part \
         of the Windows version an MSIX package names"
    )]
    FloorPart { min: u32 },
    /// `[app] version` has no form the build can state.
    #[error("flui.toml: [app] {0}")]
    Version(#[from] AppVersionError),
    /// `[app] id` names no package.
    #[error("flui.toml: [app] id `{id}` names no MSIX package: {reason}")]
    IdentityName { id: String, reason: String },
    /// A part of `[app] version` is above what a package version holds.
    #[error(
        "flui.toml: [app] version {version}: the {part} part {value} is above \
         {MAX_VERSION_PART}, the largest part of an MSIX version"
    )]
    VersionPart {
        version: String,
        part: &'static str,
        value: u64,
    },
    /// `[app] build` is above what a package version's Revision holds.
    #[error(
        "flui.toml: [app] build = {build} is above {MAX_VERSION_PART}, the largest Revision \
         (the fourth part of an MSIX version) it becomes; use a smaller build number"
    )]
    Revision { build: u64 },
    /// `[signing.windows] publisher` is not a package publisher.
    #[error("[signing.windows] publisher \"{publisher}\" is not a package publisher: {reason}")]
    Publisher { publisher: String, reason: String },
    /// The target is of an architecture MSIX does not name.
    #[error("an MSIX package holds an x64, arm64 or x86 executable; `{triple}` is none of them")]
    Architecture { triple: String },
    /// A URL scheme is longer than a protocol's name.
    #[error(
        "the URL scheme `{scheme}` is longer than the {MAX_PROTOCOL_CHARS} characters an MSIX \
         protocol's name holds"
    )]
    ProtocolName { scheme: String },
    /// A project logo cannot be a package's logo.
    #[error("{}: not an MSIX logo, which is a PNG file of at most 1 MiB: {reason}", .path.display())]
    Logo { path: PathBuf, reason: String },
    /// `<output>/msix` is not a directory an earlier build made.
    #[error(
        "{} exists without the {LAYOUT_MARKER} file a FLUI MSIX build leaves there, so the build \
         does not replace it; move it away or pass another --output",
        .layout.display()
    )]
    LayoutNotOurs { layout: PathBuf },
    /// No packager is installed.
    #[error(
        "no MSIX packager found: on Windows, makeappx from the Windows SDK (on PATH or under \
         %ProgramFiles(x86)%\\Windows Kits\\10\\bin); on other hosts, makemsix from Microsoft's \
         msix-packaging tools (https://github.com/microsoft/msix-packaging), on PATH"
    )]
    NoPackager,
    /// A signing key is named without the publisher it was issued to.
    #[error(
        "flui.toml: [signing.windows] names a signing key (`certificate` or `thumbprint`) but no \
         publisher; add `publisher`, the \
         certificate's subject (`CN=…`), which the package's identity states"
    )]
    CertificateWithoutPublisher,
    /// Both a certificate file and a thumbprint are named.
    #[error(
        "flui.toml: [signing.windows] names both `certificate` and `thumbprint`; name the `.pfx` \
         file or the certificate in your store, not both"
    )]
    CertificateAndThumbprint,
    /// A time-stamp server is named with no key to sign.
    #[error(
        "flui.toml: [signing.windows] names a `timestamp_url` but no `certificate` or \
         `thumbprint`, so nothing is signed to time-stamp"
    )]
    TimestampWithoutKey,
    /// A signing key is named on a host whose `signtool` cannot run.
    #[error(
        "flui.toml: [signing.windows] names a signing key, and signtool, which signs an MSIX \
         package, runs on Windows only; build on Windows, or remove `certificate` and \
         `thumbprint` to package unsigned and sign the package on Windows"
    )]
    SigningNeedsWindows,
    /// The certificate is not a file.
    #[error("flui.toml: [signing.windows] certificate {} is not a file", .certificate.display())]
    CertificateMissing { certificate: PathBuf },
    /// The certificate's password is not in the environment.
    #[error(
        "flui.toml names a Windows signing certificate, but {CERTIFICATE_PASSWORD_ENV} is not \
         set; set it to the certificate's password"
    )]
    PasswordUnset,
    /// `signtool` is not installed.
    #[error(
        "signtool, from the Windows SDK, is neither on PATH nor under \
         %ProgramFiles(x86)%\\Windows Kits\\10\\bin"
    )]
    NoSigntool,
}

#[cfg(test)]
mod tests;
