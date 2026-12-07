//! The MSIX package `flui build windows --msix` makes: what Windows knows a
//! packaged application by (ADR-0307 §4).
//!
//! The package's identity comes from `flui.toml`: its name from `[app] id`,
//! its version from `[app] version`, its publisher from
//! `[signing.windows] publisher`, the subject of the certificate that signs
//! it. Without a publisher the package is a test package, published by the
//! organization ID Microsoft gives unsigned packages, which
//! `Add-AppxPackage -AllowUnsigned` installs:
//!
//! ```toml
//! [signing.windows]
//! publisher = "CN=Example Corp, O=Example Corp, C=US"
//! certificate = "keys/example.pfx"   # relative to flui.toml; optional
//! ```
//!
//! The certificate's password comes from [`CERTIFICATE_PASSWORD_ENV`]; no
//! file carries it.
//!
//! What the application opens reaches `AppxManifest.xml` as `uap:Protocol`
//! and `uap:FileTypeAssociation` extensions, written from the declarations of
//! the crates the build links; a packaged process registers nothing itself
//! (`flui_native::associations::runs_packaged`). A file type offers the
//! application in "Open with" and leaves the extension's default the user's
//! (`desktop2:AllowSilentDefaultTakeOver`), the rule an unpackaged
//! registration follows.
//!
//! The build stages the package's layout under `<output>/msix/` and packs it
//! with the Windows SDK's `makeappx` on a Windows host, or with `makemsix`
//! (Microsoft's msix-packaging tools) on any other; it signs only on Windows,
//! with the SDK's `signtool`.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::build::error::{BuildError, BuildResult};
use crate::build::util::xml::{is_xml_name_text, xml_escape};
use crate::config::Project;
use crate::declarations::Declarations;

/// The environment variable holding the signing certificate's password.
pub(crate) const CERTIFICATE_PASSWORD_ENV: &str = "FLUI_WINDOWS_CERTIFICATE_PASSWORD";

/// The organization ID an unsigned package's publisher carries, which
/// Windows requires before `Add-AppxPackage -AllowUnsigned` installs it
/// (<https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package>).
const UNSIGNED_PUBLISHER_OID: &str = "OID.2.25.311729368913984317654407730594956997722=1";

/// The oldest Windows the package installs on: Windows 10 1809, the first
/// release that installs an MSIX package natively. FLUI's own floor
/// (`platform-support.toml`) stays lower, since an unpackaged application
/// runs there and registers its schemes and file types itself.
const MIN_WINDOWS_VERSION: &str = "10.0.17763.0";
/// The newest Windows the manifest states it was tested on: Windows 11 24H2.
const MAX_WINDOWS_VERSION_TESTED: &str = "10.0.26100.0";

/// How long `makeappx` or `makemsix` may take to pack the layout.
const PACK_DEADLINE: Duration = Duration::from_secs(600);
/// How long `signtool` may take to sign the package.
const SIGN_DEADLINE: Duration = Duration::from_secs(300);

/// The directory under the output that holds the package's layout.
pub(crate) const LAYOUT_DIR: &str = "msix";
/// The manifest's file name at the layout's root.
pub(crate) const MANIFEST_FILE: &str = "AppxManifest.xml";
/// The directory of the layout that holds the logos.
const LOGO_DIR: &str = "Assets";

/// The most characters a package's identity name holds.
const MAX_NAME_CHARS: usize = 50;
/// The fewest characters a package's identity name holds.
const MIN_NAME_CHARS: usize = 3;
/// The largest part of a package version.
const MAX_VERSION_PART: u64 = 65_535;
/// The most characters a publisher holds.
const MAX_PUBLISHER_CHARS: usize = 8192;
/// The most characters a protocol's name holds; the fewest is 2, which
/// [`UrlScheme`](crate::declarations::opening::UrlScheme) guarantees.
const MAX_PROTOCOL_CHARS: usize = 2048;

/// The attribute types a package publisher's names take, beside `OID.`
/// followed by an object identifier (the manifest schema's `ST_Publisher`).
const PUBLISHER_ATTRIBUTE_TYPES: [&str; 20] = [
    "CN",
    "L",
    "O",
    "OU",
    "E",
    "C",
    "S",
    "STREET",
    "T",
    "G",
    "I",
    "SN",
    "DC",
    "SERIALNUMBER",
    "Description",
    "PostalCode",
    "POBox",
    "Phone",
    "X21Address",
    "dnQualifier",
];

/// `[signing.windows]` in `flui.toml`: who publishes the MSIX package and
/// the certificate that signs it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WindowsSigning {
    /// The package's publisher, the subject of the signing certificate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) publisher: Option<Publisher>,
    /// The signing certificate (`.pfx`), relative to the directory of
    /// `flui.toml` unless absolute.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) certificate: Option<PathBuf>,
}

/// A package publisher: a distinguished name led by its common name
/// (`CN=Example Corp, O=Example Corp, C=US`), in the grammar the manifest
/// schema gives `Identity`'s `Publisher`: names joined by `, `, each an
/// attribute type, `=` and a value that is quoted or holds none of
/// `,+="<>#;`. A quoted value here holds no `"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct Publisher(String);

impl Publisher {
    /// Check `publisher`.
    ///
    /// # Errors
    ///
    /// [`MsixError::Publisher`] naming the rule it breaks.
    pub(crate) fn try_new(publisher: impl Into<String>) -> Result<Self, MsixError> {
        let publisher = publisher.into();
        let refuse = |reason: String| MsixError::Publisher {
            publisher: publisher.escape_debug().to_string(),
            reason,
        };
        if !(1..=MAX_PUBLISHER_CHARS).contains(&publisher.chars().count()) {
            return Err(refuse(format!(
                "a publisher is 1 to {MAX_PUBLISHER_CHARS} characters"
            )));
        }
        if !is_xml_name_text(&publisher) {
            return Err(refuse(
                "it holds a control character, U+FFFE or U+FFFF, which no manifest carries".into(),
            ));
        }
        let names = relative_names(&publisher).map_err(refuse)?;
        if names.first().map(|(key, _)| *key) != Some("CN") {
            return Err(refuse(
                "it starts with `CN=`, the common name of the certificate's subject".into(),
            ));
        }
        Ok(Self(publisher))
    }

    /// The distinguished name as written.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// The value of its leading `CN`, without quotes: the publisher's name
    /// as the package shows it.
    #[must_use]
    pub(crate) fn common_name(&self) -> &str {
        relative_names(&self.0)
            .ok()
            .and_then(|names| names.first().map(|(_, value)| *value))
            .expect("BUG: a publisher is checked to start with its CN when made")
    }
}

impl TryFrom<String> for Publisher {
    type Error = String;

    fn try_from(publisher: String) -> Result<Self, String> {
        Self::try_new(publisher).map_err(|error| error.to_string())
    }
}

impl From<Publisher> for String {
    fn from(publisher: Publisher) -> Self {
        publisher.0
    }
}

/// The `(type, value)` pairs of the distinguished name `name`, each value
/// without its quotes.
fn relative_names(name: &str) -> Result<Vec<(&str, &str)>, String> {
    const UNQUOTED_STOP: [char; 8] = [',', '+', '=', '"', '<', '>', '#', ';'];
    let mut names = Vec::new();
    let mut rest = name;
    loop {
        let (key, after_key) = rest
            .split_once('=')
            .ok_or_else(|| format!("`{rest}` is not `type=value`"))?;
        if !is_publisher_attribute_type(key) {
            return Err(format!(
                "`{key}` is not an attribute type a package publisher takes"
            ));
        }
        let (value, after_value) = if let Some(quoted) = after_key.strip_prefix('"') {
            let end = quoted
                .find('"')
                .ok_or_else(|| format!("the value of `{key}` opens a quote it never closes"))?;
            (&quoted[..end], &quoted[end + 1..])
        } else {
            let end = after_key.find(UNQUOTED_STOP).unwrap_or(after_key.len());
            (&after_key[..end], &after_key[end..])
        };
        if value.is_empty() {
            return Err(format!("`{key}` has an empty value"));
        }
        names.push((key, value));
        if after_value.is_empty() {
            return Ok(names);
        }
        rest = after_value.strip_prefix(", ").ok_or_else(|| {
            format!(
                "`{after_value}` follows a value: names are joined by `, `, and a value holding \
                 one of `,+=\"<>#;` is quoted"
            )
        })?;
    }
}

/// Whether `key` is an attribute type of [`PUBLISHER_ATTRIBUTE_TYPES`], or
/// `OID.` and an object identifier of two or more arcs.
fn is_publisher_attribute_type(key: &str) -> bool {
    if PUBLISHER_ATTRIBUTE_TYPES.contains(&key) {
        return true;
    }
    let Some(oid) = key.strip_prefix("OID.") else {
        return false;
    };
    let arcs: Vec<&str> = oid.split('.').collect();
    arcs.len() >= 2
        && arcs.iter().all(|arc| {
            !arc.is_empty()
                && arc.chars().all(|c| c.is_ascii_digit())
                && (*arc == "0" || !arc.starts_with('0'))
        })
}

/// The processor architecture an MSIX package states for its executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Architecture {
    X64,
    Arm64,
    X86,
}

impl Architecture {
    /// The architecture of the Windows target `triple`.
    ///
    /// # Errors
    ///
    /// [`MsixError::Architecture`] for a triple of another architecture.
    pub(crate) fn of_triple(triple: &str) -> Result<Self, MsixError> {
        match triple.split('-').next() {
            Some("x86_64") => Ok(Self::X64),
            Some("aarch64") => Ok(Self::Arm64),
            Some("i686") => Ok(Self::X86),
            _ => Err(MsixError::Architecture {
                triple: triple.to_owned(),
            }),
        }
    }

    /// The architecture as `ProcessorArchitecture` and the Windows SDK's
    /// `bin` directories name it.
    #[must_use]
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::X64 => "x64",
            Self::Arm64 => "arm64",
            Self::X86 => "x86",
        }
    }
}

/// Who publishes a package.
#[derive(Debug, Clone, PartialEq, Eq)]
enum PackagePublisher {
    /// The publisher `flui.toml` names.
    Declared(Publisher),
    /// No publisher is named: an unsigned test package.
    Test,
}

/// The identity of an MSIX package: `Identity`'s four attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    name: String,
    publisher: PackagePublisher,
    version: String,
    architecture: Architecture,
}

impl Identity {
    /// The identity of the application `id` at `version`
    /// (`[app] version`'s `major`, `minor` and `patch`), published by
    /// `publisher` (a test package when `None`), for the target `triple`.
    ///
    /// # Errors
    ///
    /// When `id` names no package ([`identity_name`]), a version part is
    /// above 65535 ([`package_version`]) or `triple` is not an architecture
    /// MSIX names.
    pub(crate) fn try_new(
        id: &str,
        version: [u64; 3],
        publisher: Option<&Publisher>,
        triple: &str,
    ) -> Result<Self, MsixError> {
        Ok(Self {
            name: identity_name(id)?,
            publisher: publisher.map_or(PackagePublisher::Test, |publisher| {
                PackagePublisher::Declared(publisher.clone())
            }),
            version: package_version(version)?,
            architecture: Architecture::of_triple(triple)?,
        })
    }

    /// Whether the package is an unsigned test package.
    #[must_use]
    pub(crate) fn is_test_package(&self) -> bool {
        self.publisher == PackagePublisher::Test
    }

    /// `Identity`'s `Publisher`: the declared one, or for a test package
    /// `CN=<name>` with the organization ID of an unsigned package.
    #[must_use]
    pub(crate) fn publisher(&self) -> String {
        match &self.publisher {
            PackagePublisher::Declared(publisher) => publisher.as_str().to_owned(),
            PackagePublisher::Test => format!("CN={}, {UNSIGNED_PUBLISHER_OID}", self.name),
        }
    }

    /// The file name `makeappx` and Visual Studio give the package:
    /// `<name>_<version>_<architecture>.msix`.
    #[must_use]
    pub(crate) fn package_file_name(&self) -> String {
        format!(
            "{}_{}_{}.msix",
            self.name,
            self.version,
            self.architecture.as_str()
        )
    }
}

/// The package name of the application `id`: `id` with `_` as `-`, 3 to 50
/// of `A-Za-z0-9.-` (the manifest schema's `ST_PackageName`).
///
/// # Errors
///
/// [`MsixError::IdentityName`] for any other character or length.
pub(crate) fn identity_name(id: &str) -> Result<String, MsixError> {
    let name = id.replace('_', "-");
    let refuse = |reason: String| MsixError::IdentityName {
        id: id.to_owned(),
        reason,
    };
    if let Some(c) = name
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-')))
    {
        return Err(refuse(format!(
            "it holds {c:?}; a package name takes ASCII letters, digits, `.` and `-`"
        )));
    }
    if !(MIN_NAME_CHARS..=MAX_NAME_CHARS).contains(&name.len()) {
        return Err(refuse(format!(
            "it is {} characters; a package name is {MIN_NAME_CHARS} to {MAX_NAME_CHARS}",
            name.len()
        )));
    }
    Ok(name)
}

/// The package version of `[major, minor, patch]`: `major.minor.patch.0`, the
/// revision 0 that the Store requires.
///
/// # Errors
///
/// [`MsixError::VersionPart`] for a part above 65535.
pub(crate) fn package_version(version: [u64; 3]) -> Result<String, MsixError> {
    let [major, minor, patch] = version;
    for (part, value) in [("major", major), ("minor", minor), ("patch", patch)] {
        if value > MAX_VERSION_PART {
            return Err(MsixError::VersionPart {
                version: format!("{major}.{minor}.{patch}"),
                part,
                value,
            });
        }
    }
    Ok(format!("{major}.{minor}.{patch}.0"))
}

/// What `AppxManifest.xml` states.
pub(crate) struct ManifestFacts<'a> {
    pub(crate) identity: &'a Identity,
    /// The name the application is shown by (`[app] display_name`, else
    /// `[app] name`).
    pub(crate) shown_name: &'a str,
    /// The executable's file name at the layout's root.
    pub(crate) executable: &'a str,
    /// What the application opens.
    pub(crate) declarations: &'a Declarations,
}

/// `AppxManifest.xml` of a desktop application: one full-trust
/// `Application`, its logos under `Assets\`, and an `Extensions` element
/// only when the application opens a URL scheme or a file type. Every value
/// is escaped as an XML attribute or text.
///
/// # Errors
///
/// [`MsixError::ProtocolName`] for a URL scheme longer than a protocol's
/// name holds.
pub(crate) fn appx_manifest(facts: &ManifestFacts<'_>) -> Result<String, MsixError> {
    let identity = facts.identity;
    let publisher_display_name = match &identity.publisher {
        PackagePublisher::Declared(publisher) => publisher.common_name(),
        PackagePublisher::Test => facts.shown_name,
    };
    let shown = xml_escape(facts.shown_name);
    let mut manifest = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n\
         <Package\n  \
         xmlns=\"http://schemas.microsoft.com/appx/manifest/foundation/windows10\"\n  \
         xmlns:uap=\"http://schemas.microsoft.com/appx/manifest/uap/windows10\"\n  \
         xmlns:desktop2=\"http://schemas.microsoft.com/appx/manifest/desktop/windows10/2\"\n  \
         xmlns:rescap=\"http://schemas.microsoft.com/appx/manifest/foundation/windows10/restrictedcapabilities\"\n  \
         IgnorableNamespaces=\"uap desktop2 rescap\">\n  \
         <Identity Name=\"{name}\" Publisher=\"{publisher}\" Version=\"{version}\" \
         ProcessorArchitecture=\"{architecture}\"/>\n  \
         <Properties>\n    \
         <DisplayName>{shown}</DisplayName>\n    \
         <PublisherDisplayName>{publisher_display_name}</PublisherDisplayName>\n    \
         <Logo>{store_logo}</Logo>\n  \
         </Properties>\n  \
         <Dependencies>\n    \
         <TargetDeviceFamily Name=\"Windows.Desktop\" MinVersion=\"{MIN_WINDOWS_VERSION}\" \
         MaxVersionTested=\"{MAX_WINDOWS_VERSION_TESTED}\"/>\n  \
         </Dependencies>\n  \
         <Resources>\n    \
         <Resource Language=\"en-us\"/>\n  \
         </Resources>\n  \
         <Applications>\n    \
         <Application Id=\"App\" Executable=\"{executable}\" \
         EntryPoint=\"Windows.FullTrustApplication\">\n      \
         <uap:VisualElements DisplayName=\"{shown}\" Description=\"{shown}\" \
         BackgroundColor=\"transparent\" Square150x150Logo=\"{square150}\" \
         Square44x44Logo=\"{square44}\"/>\n",
        name = xml_escape(&identity.name),
        publisher = xml_escape(&identity.publisher()),
        version = xml_escape(&identity.version),
        architecture = identity.architecture.as_str(),
        publisher_display_name = xml_escape(publisher_display_name),
        store_logo = xml_escape(&Logo::Store.manifest_path()),
        executable = xml_escape(facts.executable),
        square150 = xml_escape(&Logo::Square150.manifest_path()),
        square44 = xml_escape(&Logo::Square44.manifest_path()),
    );
    let extensions = extensions(facts.declarations)?;
    if !extensions.is_empty() {
        manifest.push_str("      <Extensions>\n");
        manifest.push_str(&extensions);
        manifest.push_str("      </Extensions>\n");
    }
    manifest.push_str(
        "    </Application>\n  \
         </Applications>\n  \
         <Capabilities>\n    \
         <rescap:Capability Name=\"runFullTrust\"/>\n  \
         </Capabilities>\n\
         </Package>\n",
    );
    Ok(manifest)
}

/// One `uap:Extension` per URL scheme and per file type `declarations`
/// gives, or nothing.
fn extensions(declarations: &Declarations) -> Result<String, MsixError> {
    let mut extensions = String::new();
    for (scheme, _) in declarations.url_schemes() {
        let scheme = scheme.as_str();
        if scheme.chars().count() > MAX_PROTOCOL_CHARS {
            return Err(MsixError::ProtocolName {
                scheme: scheme.to_owned(),
            });
        }
        write!(
            extensions,
            "        <uap:Extension Category=\"windows.protocol\">\n          \
             <uap:Protocol Name=\"{}\"/>\n        \
             </uap:Extension>\n",
            xml_escape(scheme)
        )
        .expect("BUG: writing to a String does not fail");
    }
    for (file_type, _) in declarations.file_types() {
        let extension = file_type.extension();
        // A `FileTypeAssociation` name is 1 to 64 lower-case characters
        // without spaces; an extension is 1 to 32 ASCII letters and digits,
        // kept in lower case, when it is declared.
        assert!(
            (1..=64).contains(&extension.len())
                && !extension
                    .chars()
                    .any(|c| c.is_ascii_uppercase() || c == ' '),
            "BUG: a declared extension is 1 to 32 lower-case letters and digits"
        );
        write!(
            extensions,
            "        <uap:Extension Category=\"windows.fileTypeAssociation\">\n          \
             <uap:FileTypeAssociation Name=\"{extension}\" \
             desktop2:AllowSilentDefaultTakeOver=\"true\">\n            \
             <uap:DisplayName>{name}</uap:DisplayName>\n            \
             <uap:SupportedFileTypes>\n              \
             <uap:FileType ContentType=\"{mime}\">.{extension}</uap:FileType>\n            \
             </uap:SupportedFileTypes>\n          \
             </uap:FileTypeAssociation>\n        \
             </uap:Extension>\n",
            extension = xml_escape(extension),
            name = xml_escape(file_type.name()),
            mime = xml_escape(file_type.mime()),
        )
        .expect("BUG: writing to a String does not fail");
    }
    Ok(extensions)
}

/// The logos a package's manifest names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Logo {
    /// `Properties`' `Logo`, 50x50.
    Store,
    /// The Start tile, 150x150.
    Square150,
    /// The taskbar and the app list, 44x44.
    Square44,
}

impl Logo {
    /// Every logo, in the order the build reports them.
    pub(crate) const ALL: [Self; 3] = [Self::Store, Self::Square150, Self::Square44];

    /// The logo's file name in the layout's `Assets` and in the project's
    /// `platforms/windows/Assets`.
    #[must_use]
    pub(crate) fn file_name(self) -> &'static str {
        match self {
            Self::Store => "StoreLogo.png",
            Self::Square150 => "Square150x150Logo.png",
            Self::Square44 => "Square44x44Logo.png",
        }
    }

    /// FLUI's logo, used when the project has none.
    fn default_png(self) -> &'static [u8] {
        match self {
            Self::Store => include_bytes!("../templates/windows/StoreLogo.png"),
            Self::Square150 => include_bytes!("../templates/windows/Square150x150Logo.png"),
            Self::Square44 => include_bytes!("../templates/windows/Square44x44Logo.png"),
        }
    }

    /// The path the manifest names the logo by, relative to the layout.
    fn manifest_path(self) -> String {
        format!("{LOGO_DIR}\\{}", self.file_name())
    }
}

/// Where a staged logo came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogoSource {
    /// The project's `platforms/windows/Assets`.
    Project,
    /// FLUI's default.
    Default,
}

/// The directory of a project's own logos, relative to `flui.toml`.
pub(crate) fn project_logo_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("platforms").join("windows").join(LOGO_DIR)
}

/// The eight bytes every PNG file starts with.
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

/// Stage the layout of a package at `layout`: the executable, `assets`,
/// `manifest` as `AppxManifest.xml` and the logos, the project's from
/// `project_dir` where it has them. An earlier layout there is replaced.
/// Where each logo came from.
///
/// # Errors
///
/// A symbolic link at `layout`, a project logo that is not a PNG, and the
/// failure to copy or write a file.
pub(crate) fn stage(
    layout: &Path,
    executable: &Path,
    assets: &[crate::build::assets::PackagedAsset],
    manifest: &str,
    project_dir: &Path,
) -> BuildResult<Vec<(Logo, LogoSource)>> {
    // Every logo is read and checked before an earlier layout is removed.
    let mut logos = Vec::with_capacity(Logo::ALL.len());
    for logo in Logo::ALL {
        let path = project_logo_dir(project_dir).join(logo.file_name());
        match std::fs::read(&path) {
            Ok(bytes) if bytes.starts_with(&PNG_SIGNATURE) => {
                logos.push((logo, LogoSource::Project, bytes));
            }
            Ok(_) => return Err(MsixError::Logo { path }.into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                logos.push((logo, LogoSource::Default, logo.default_png().to_vec()));
            }
            Err(error) => return Err(error.into()),
        }
    }
    let executable_name = executable.file_name().ok_or_else(|| {
        BuildError::invalid_config(
            "artifacts.executable",
            format!("executable path {} has no file name", executable.display()),
        )
    })?;

    match std::fs::symlink_metadata(layout) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(BuildError::invalid_config(
                "msix layout",
                format!(
                    "refusing to replace the symbolic link {} with the package layout",
                    layout.display()
                ),
            ));
        }
        Ok(_) => std::fs::remove_dir_all(layout)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let logo_dir = layout.join(LOGO_DIR);
    std::fs::create_dir_all(&logo_dir)?;
    std::fs::copy(executable, layout.join(executable_name))?;
    std::fs::write(layout.join(MANIFEST_FILE), manifest)?;
    for (logo, _, bytes) in &logos {
        std::fs::write(logo_dir.join(logo.file_name()), bytes)?;
    }
    crate::build::assets::stage(assets, layout)?;
    Ok(logos
        .into_iter()
        .map(|(logo, source, _)| (logo, source))
        .collect())
}

/// Where a host finds the packaging tools: its `PATH`, and on Windows the
/// Windows SDK's `bin` directories under `%ProgramFiles(x86)%`.
#[derive(Debug, Clone)]
pub(crate) struct ToolSearch {
    /// Whether the host is Windows.
    pub(crate) windows: bool,
    /// The host's `PATH`.
    pub(crate) path: Option<OsString>,
    /// `%ProgramFiles(x86)%`, read only on a Windows host.
    pub(crate) program_files_x86: Option<OsString>,
    /// The SDK's name for the host's architecture (`x64`, `arm64`, `x86`).
    pub(crate) host_architecture: &'static str,
}

impl ToolSearch {
    /// Where this process finds the tools.
    #[must_use]
    pub(crate) fn of_this_host() -> Self {
        Self {
            windows: cfg!(windows),
            path: std::env::var_os("PATH"),
            program_files_x86: std::env::var_os("ProgramFiles(x86)"),
            host_architecture: match std::env::consts::ARCH {
                "aarch64" => "arm64",
                "x86" => "x86",
                _ => "x64",
            },
        }
    }

    /// The Windows SDK's `tool` (`makeappx`, `signtool`): on `PATH`, else in
    /// the highest SDK version's directory for the host's architecture.
    fn windows_sdk_tool(&self, tool: &str) -> Option<PathBuf> {
        self.on_path(tool).or_else(|| {
            let bin = Path::new(self.program_files_x86.as_deref()?)
                .join("Windows Kits")
                .join("10")
                .join("bin");
            let executable = format!("{tool}.exe");
            std::fs::read_dir(bin)
                .ok()?
                .filter_map(Result::ok)
                .filter_map(|entry| {
                    let version = sdk_version(&entry.file_name())?;
                    let path = entry.path().join(self.host_architecture).join(&executable);
                    path.is_file().then_some((version, path))
                })
                .max_by(|(a, _), (b, _)| a.cmp(b))
                .map(|(_, path)| path)
        })
    }

    /// `tool` on `PATH`.
    fn on_path(&self, tool: &str) -> Option<PathBuf> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        which::which_in(tool, self.path.as_deref(), cwd).ok()
    }
}

/// The parts of an SDK version directory's name (`10.0.26100.0`), compared
/// as numbers; `None` for a directory that is not one.
fn sdk_version(name: &OsStr) -> Option<Vec<u32>> {
    name.to_str()?
        .split('.')
        .map(|part| part.parse::<u32>().ok())
        .collect::<Option<Vec<u32>>>()
}

/// The tool that packs a layout into an `.msix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packager {
    /// The Windows SDK's `makeappx`, on a Windows host.
    MakeAppx(PathBuf),
    /// `makemsix` from Microsoft's msix-packaging tools, on any other host.
    MakeMsix(PathBuf),
}

impl Packager {
    /// The packager `search` finds: `makeappx` on a Windows host, `makemsix`
    /// on any other; `None` when it finds none.
    #[must_use]
    pub(crate) fn find(search: &ToolSearch) -> Option<Self> {
        if search.windows {
            search.windows_sdk_tool("makeappx").map(Self::MakeAppx)
        } else {
            search.on_path("makemsix").map(Self::MakeMsix)
        }
    }

    /// The arguments that pack `layout` into `package`, replacing it.
    #[must_use]
    pub(crate) fn args(&self, layout: &Path, package: &Path) -> Vec<OsString> {
        let mut args: Vec<OsString> = match self {
            Self::MakeAppx(_) => vec!["pack".into(), "/o".into(), "/d".into()],
            Self::MakeMsix(_) => vec!["pack".into(), "-d".into()],
        };
        args.push(layout.as_os_str().to_owned());
        args.push(match self {
            Self::MakeAppx(_) => "/p".into(),
            Self::MakeMsix(_) => "-p".into(),
        });
        args.push(package.as_os_str().to_owned());
        args
    }

    fn program(&self) -> &Path {
        match self {
            Self::MakeAppx(path) | Self::MakeMsix(path) => path,
        }
    }
}

/// Pack `layout` into `package` with `packager`, under [`PACK_DEADLINE`].
///
/// # Errors
///
/// [`BuildError::CommandFailed`] when the packager cannot start, fails, runs
/// past its deadline or writes no package.
pub(crate) fn pack(packager: &Packager, layout: &Path, package: &Path) -> BuildResult<()> {
    if package.exists() {
        std::fs::remove_file(package)?;
    }
    let args = packager.args(layout, package);
    let shown = rendered(packager.program(), &args);
    run_tool(packager.program(), &args, &shown, PACK_DEADLINE)?;
    if package.is_file() {
        Ok(())
    } else {
        Err(BuildError::CommandFailed {
            command: shown,
            exit_code: 0,
            stderr: format!("it wrote no package at {}", package.display()),
        })
    }
}

/// The certificate a package is signed with, decided before the build.
///
/// `signing` is `flui.toml`'s `[signing.windows]`, its certificate relative
/// to `project_dir`; `windows_host` says whether `signtool` can run here,
/// and `env` reads an environment variable (one set to an empty string
/// counts as unset). `None` when no certificate is named.
///
/// # Errors
///
/// A certificate without a publisher, on a host other than Windows, that is
/// not a file, or whose password is not in the environment.
pub(crate) fn signing_certificate(
    signing: Option<&WindowsSigning>,
    project_dir: &Path,
    windows_host: bool,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Option<PathBuf>, MsixError> {
    let Some(signing) = signing else {
        return Ok(None);
    };
    let Some(certificate) = &signing.certificate else {
        return Ok(None);
    };
    if signing.publisher.is_none() {
        return Err(MsixError::CertificateWithoutPublisher);
    }
    if !windows_host {
        return Err(MsixError::SigningNeedsWindows);
    }
    let certificate = project_dir.join(certificate);
    if !certificate.is_file() {
        return Err(MsixError::CertificateMissing { certificate });
    }
    if env(CERTIFICATE_PASSWORD_ENV).is_none_or(|password| password.is_empty()) {
        return Err(MsixError::PasswordUnset);
    }
    Ok(Some(certificate))
}

/// Sign `package` with `certificate` through the SDK's `signtool`, the
/// password read from [`CERTIFICATE_PASSWORD_ENV`]. Never called off
/// Windows: a Linux host may have an unrelated tool of the same name (NSS's).
///
/// # Errors
///
/// No `signtool`, no password, or `signtool` failing; no message carries
/// the password.
fn sign(search: &ToolSearch, certificate: &Path, package: &Path) -> BuildResult<()> {
    debug_assert!(search.windows, "signtool runs on a Windows host only");
    let signtool = search
        .windows_sdk_tool("signtool")
        .ok_or(MsixError::NoSigntool)?;
    let password = std::env::var_os(CERTIFICATE_PASSWORD_ENV)
        .filter(|password| !password.is_empty())
        .ok_or(MsixError::PasswordUnset)?;
    let mut args: Vec<OsString> = vec![
        "sign".into(),
        "/fd".into(),
        "SHA256".into(),
        "/f".into(),
        certificate.as_os_str().to_owned(),
        "/p".into(),
    ];
    let shown = {
        let mut shown_args = args.clone();
        shown_args.push(format!("%{CERTIFICATE_PASSWORD_ENV}%").into());
        shown_args.push(package.as_os_str().to_owned());
        rendered(&signtool, &shown_args)
    };
    args.push(password);
    args.push(package.as_os_str().to_owned());
    run_tool(&signtool, &args, &shown, SIGN_DEADLINE)
}

/// `program` and `args` as one line, for a message.
fn rendered(program: &Path, args: &[OsString]) -> String {
    std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(OsStr::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Run `program` with `args` under `deadline`; a failure is reported as
/// `shown`, with what the tool printed (`makeappx` prints its errors on
/// stdout).
fn run_tool(program: &Path, args: &[OsString], shown: &str, deadline: Duration) -> BuildResult<()> {
    crate::ui::debug(format!("running: {shown}"));
    let output = crate::proc::output_with_timeout(Command::new(program).args(args), deadline)
        .map_err(|error| BuildError::CommandFailed {
            command: shown.to_owned(),
            exit_code: -1,
            stderr: error.to_string(),
        })?;
    if output.status.success() {
        return Ok(());
    }
    let printed = [output.stdout, output.stderr]
        .iter()
        .map(|stream| String::from_utf8_lossy(stream).trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Err(BuildError::CommandFailed {
        command: shown.to_owned(),
        exit_code: output.status.code().unwrap_or(-1),
        stderr: printed,
    })
}

/// An MSIX build of one project, with every refusal made before the
/// application compiles.
#[derive(Debug, Clone)]
pub(crate) struct MsixPlan {
    identity: Identity,
    shown_name: String,
    project_dir: PathBuf,
    certificate: Option<PathBuf>,
}

/// A package an MSIX build wrote.
#[derive(Debug, Clone)]
pub(crate) struct MsixPackage {
    /// The `.msix` file.
    pub(crate) path: PathBuf,
    /// Its size in bytes.
    pub(crate) size_bytes: u64,
    /// Whether `signtool` signed it.
    pub(crate) signed: bool,
    /// Where each logo came from.
    pub(crate) logos: Vec<(Logo, LogoSource)>,
}

impl MsixPlan {
    /// The package `project` makes for the target `triple`, on a host that
    /// is Windows when `windows_host`, `env` reading the environment.
    ///
    /// # Errors
    ///
    /// The identity's refusals ([`Identity::try_new`]) and the signing
    /// certificate's ([`signing_certificate`]).
    pub(crate) fn try_new(
        project: &Project,
        triple: &str,
        windows_host: bool,
        env: &dyn Fn(&str) -> Option<OsString>,
    ) -> Result<Self, MsixError> {
        let app = &project.config.app;
        let signing = project.config.signing.windows.as_ref();
        let identity = Identity::try_new(
            app.id.as_str(),
            app.version.release_components(),
            signing.and_then(|signing| signing.publisher.as_ref()),
            triple,
        )?;
        let certificate = signing_certificate(signing, &project.dir, windows_host, env)?;
        Ok(Self {
            identity,
            shown_name: app.shown_name().to_owned(),
            project_dir: project.dir.clone(),
            certificate,
        })
    }

    /// The package's identity.
    #[must_use]
    pub(crate) fn identity(&self) -> &Identity {
        &self.identity
    }

    /// Stage the layout of `executable` under `output_dir`, then pack and,
    /// with a certificate, sign it beside the layout.
    ///
    /// # Errors
    ///
    /// The manifest's, the layout's and the tools' refusals; with no
    /// packager, [`MsixError::NoPackager`], the layout left in place.
    pub(crate) fn package(
        &self,
        executable: &Path,
        declarations: &Declarations,
        output_dir: &Path,
        search: &ToolSearch,
    ) -> BuildResult<MsixPackage> {
        let executable_name = executable
            .file_name()
            .map(OsStr::to_string_lossy)
            .ok_or_else(|| {
                BuildError::invalid_config(
                    "artifacts.executable",
                    format!("executable path {} has no file name", executable.display()),
                )
            })?;
        let manifest = appx_manifest(&ManifestFacts {
            identity: &self.identity,
            shown_name: &self.shown_name,
            executable: &executable_name,
            declarations,
        })?;
        let assets = crate::build::assets::of_project(&self.project_dir)?;
        let layout = output_dir.join(LAYOUT_DIR);
        let logos = stage(&layout, executable, &assets, &manifest, &self.project_dir)?;

        let packager = Packager::find(search).ok_or_else(|| MsixError::NoPackager {
            layout: layout.clone(),
        })?;
        let path = output_dir.join(self.identity.package_file_name());
        pack(&packager, &layout, &path)?;
        if let Some(certificate) = &self.certificate {
            sign(search, certificate, &path)?;
        }
        let size_bytes = std::fs::metadata(&path)?.len();
        Ok(MsixPackage {
            path,
            size_bytes,
            signed: self.certificate.is_some(),
            logos,
        })
    }
}

/// Why an MSIX package cannot be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub(crate) enum MsixError {
    /// `--msix` outside a FLUI project.
    #[error(
        "--msix packages the application flui.toml describes ([app] id and version), and no \
         flui.toml is at or above {}",
        .dir.display()
    )]
    NoProject { dir: PathBuf },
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
    /// A project logo is not a PNG.
    #[error("{}: not a PNG file; an MSIX logo is a PNG", .path.display())]
    Logo { path: PathBuf },
    /// No packager is installed.
    #[error(
        "no MSIX packager found: on Windows, makeappx from the Windows SDK (on PATH or under \
         %ProgramFiles(x86)%\\Windows Kits\\10\\bin); on other hosts, makemsix from Microsoft's \
         msix-packaging tools (https://github.com/microsoft/msix-packaging), on PATH. The \
         package layout, its AppxManifest.xml included, is staged at {}",
        .layout.display()
    )]
    NoPackager { layout: PathBuf },
    /// A certificate is named without the publisher it was issued to.
    #[error(
        "flui.toml: [signing.windows] names a certificate but no publisher; add `publisher`, the \
         certificate's subject (`CN=…`), which the package's identity states"
    )]
    CertificateWithoutPublisher,
    /// A certificate is named on a host whose `signtool` cannot run.
    #[error(
        "flui.toml: [signing.windows] names a certificate, and signtool, which signs an MSIX \
         package, runs on Windows only; build on Windows, or remove `certificate` to package \
         unsigned and sign the package on Windows"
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
