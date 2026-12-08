//! The identity of an MSIX package: `Identity`'s `Name`, `Version`,
//! `ProcessorArchitecture` and `Publisher`.

use super::Error;
use super::publisher::Publisher;

/// The organization ID an unsigned package's publisher carries, which
/// Windows requires before `Add-AppxPackage -AllowUnsigned` installs it
/// (<https://learn.microsoft.com/en-us/windows/msix/package/unsigned-package>).
const UNSIGNED_PUBLISHER_OID: &str = "OID.2.25.311729368913984317654407730594956997722=1";

/// The most characters a package's identity name holds.
pub(super) const MAX_NAME_CHARS: usize = 50;
/// The fewest characters a package's identity name holds.
pub(super) const MIN_NAME_CHARS: usize = 3;
/// The largest part of a package version.
pub(super) const MAX_VERSION_PART: u64 = 65_535;

/// The processor architecture an MSIX package states for its executable.
///
/// `flui build windows` builds `x86_64-pc-windows-msvc` alone, so the CLI
/// makes x64 packages until that command takes another target; the other
/// architectures are the ones the manifest names for the Windows triples of
/// Rust.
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
    /// [`Error::Architecture`] for a triple of another architecture.
    pub(crate) fn of_triple(triple: &str) -> Result<Self, Error> {
        match triple.split('-').next() {
            Some("x86_64") => Ok(Self::X64),
            Some("aarch64") => Ok(Self::Arm64),
            Some("i686") => Ok(Self::X86),
            _ => Err(Error::Architecture {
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
pub(super) enum PackagePublisher {
    /// The publisher `flui.toml` names.
    Declared(Publisher),
    /// No publisher is named: an unsigned test package.
    Test,
}

/// The identity of an MSIX package: `Identity`'s four attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Identity {
    pub(super) name: String,
    pub(super) publisher: PackagePublisher,
    pub(super) version: String,
    pub(super) architecture: Architecture,
}

impl Identity {
    /// The identity of the application `id` at `version` (MSIX's
    /// `Major.Minor.Build.Revision`, from
    /// [`PackageNumbers::msix_version`](crate::build::app_version::PackageNumbers)),
    /// published by `publisher` (a test package when `None`), for the target
    /// `triple`.
    ///
    /// # Errors
    ///
    /// When `id` names no package ([`identity_name`]), a version part is
    /// above 65535 ([`package_version`]) or `triple` is not an architecture
    /// MSIX names.
    pub(crate) fn try_new(
        id: &str,
        version: [u64; 4],
        publisher: Option<&Publisher>,
        triple: &str,
    ) -> Result<Self, Error> {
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

/// The names Windows reserves for a device, which a package name neither is
/// nor starts with followed by `.`.
const DEVICE_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// The package name of the application `id`: `id` with `_` as `-`, 3 to 50
/// of `A-Za-z0-9.-` (the manifest schema's `ST_PackageName`), and none of
/// the strings the schema prohibits, compared in any case: a device name
/// (`con`, `com1`) alone or before a `.`, a name ending in `.`, or an
/// internationalized label (`xn--`) at its start or after a `.`
/// (<https://learn.microsoft.com/en-us/uwp/schemas/appxpackage/appxmanifestschema/element-identity>,
/// "Remarks").
///
/// # Errors
///
/// [`Error::IdentityName`] for any other character or length, or a
/// prohibited string.
pub(super) fn identity_name(id: &str) -> Result<String, Error> {
    let name = id.replace('_', "-");
    let refuse = |reason: String| Error::IdentityName {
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
    // ASCII alone is left, so bytes count characters.
    if !(MIN_NAME_CHARS..=MAX_NAME_CHARS).contains(&name.len()) {
        return Err(refuse(format!(
            "it is {} characters; a package name is {MIN_NAME_CHARS} to {MAX_NAME_CHARS}",
            name.len()
        )));
    }
    let lower = name.to_ascii_lowercase();
    let first_label = lower.split('.').next().unwrap_or_default();
    if DEVICE_NAMES.contains(&first_label) {
        return Err(refuse(format!(
            "`{first_label}` is a name Windows reserves for a device, which a package name \
             neither is nor starts with"
        )));
    }
    if lower.ends_with('.') {
        return Err(refuse("a package name does not end with `.`".to_owned()));
    }
    if lower.starts_with("xn--") || lower.contains(".xn--") {
        return Err(refuse(
            "a package name holds no label starting with `xn--` (`_` becomes `-`, so `xn__` \
             does too)"
                .to_owned(),
        ));
    }
    Ok(name)
}

/// The package version `major.minor.build.revision` of `version`.
///
/// # Errors
///
/// [`Error::VersionPart`] for a part of `[app] version` above 65535,
/// [`Error::Revision`] for an `[app] build` above it.
pub(super) fn package_version(version: [u64; 4]) -> Result<String, Error> {
    let [major, minor, patch, revision] = version;
    for (part, value) in [("major", major), ("minor", minor), ("patch", patch)] {
        if value > MAX_VERSION_PART {
            return Err(Error::VersionPart {
                version: format!("{major}.{minor}.{patch}"),
                part,
                value,
            });
        }
    }
    if revision > MAX_VERSION_PART {
        return Err(Error::Revision { build: revision });
    }
    Ok(format!("{major}.{minor}.{patch}.{revision}"))
}
