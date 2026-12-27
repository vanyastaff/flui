//! Validated newtypes for the values `flui create` takes: a project name, an
//! organization identifier and the project's destination path. Each one can
//! only be constructed through its validation, so a command that holds one
//! never re-checks it.

use crate::error::{CliError, CliResult};
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::fmt::{self, Display, Formatter};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::str::FromStr;

/// Reserved Rust keywords that cannot be used as project names.
///
/// **Sorted lexicographically** for use with `binary_search`.
const RESERVED_KEYWORDS: &[&str] = &[
    "Self", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue",
    "crate", "do", "dyn", "else", "enum", "extern", "false", "final", "fn", "for", "gen", "if",
    "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv", "pub",
    "ref", "return", "self", "static", "struct", "super", "trait", "true", "try", "type", "typeof",
    "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

// ============================================================================
// ProjectName
// ============================================================================

/// A validated project name.
///
/// Project names must:
/// - Not be empty
/// - Contain only alphanumeric characters, hyphens, and underscores
/// - Not start with a number
/// - Not be a Rust keyword
///
/// # Implements
///
/// - `Debug`, `Clone`, `PartialEq`, `Eq`, `Hash`
/// - `Display`
/// - `AsRef<str>`, `Borrow<str>`
/// - `FromStr`, `TryFrom<String>`, `TryFrom<&str>`
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct ProjectName(String);

impl ProjectName {
    /// Create a new validated project name.
    ///
    /// # Errors
    ///
    /// Returns `CliError::InvalidProjectName` if the name:
    /// - Is empty
    /// - Contains characters other than alphanumeric, hyphens, or underscores
    /// - Starts with a number
    /// - Is a reserved Rust keyword
    pub(crate) fn new(name: impl Into<String>) -> CliResult<Self> {
        let name = name.into();
        Self::validate(&name)?;
        Ok(Self(name))
    }

    /// Create a validated name for a project about to be generated.
    ///
    /// # Errors
    ///
    /// Beside [`new`](Self::new)'s, `CliError::InvalidProjectName` for a name whose generated
    /// project could never build. `flui.toml` may still hold one: `[app] name` need not be the
    /// name of a cargo package.
    pub(crate) fn for_new_project(name: impl Into<String>) -> CliResult<Self> {
        let name = Self::new(name)?;
        let reason = match name.as_str() {
            "flui" => "is the name of the framework's own crate, which the project depends on",
            // Cargo refuses a binary named as a directory of its `target/`.
            "build" | "deps" | "examples" | "incremental" => {
                "is a directory cargo keeps in `target/`, and cargo builds no program of that name"
            }
            _ => return Ok(name),
        };
        Err(CliError::InvalidProjectName {
            reason: format!("'{name}' {reason}"),
            name: name.into(),
        })
    }

    /// Get the project name as a string slice.
    #[inline]
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    /// Validate a project name.
    fn validate(name: &str) -> CliResult<()> {
        if name.is_empty() {
            return Err(CliError::InvalidProjectName {
                name: name.to_string(),
                reason: "Project name cannot be empty".to_string(),
            });
        }

        if !name
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
        {
            return Err(CliError::InvalidProjectName {
                name: name.to_string(),
                reason: "Project name must contain only alphanumeric characters, hyphens, and underscores".to_string(),
            });
        }

        if name.starts_with(|c: char| c.is_numeric()) {
            return Err(CliError::InvalidProjectName {
                name: name.to_string(),
                reason: "Project name cannot start with a number".to_string(),
            });
        }

        if RESERVED_KEYWORDS.binary_search(&name).is_ok() {
            return Err(CliError::InvalidProjectName {
                name: name.to_string(),
                reason: format!("'{name}' is a reserved Rust keyword"),
            });
        }

        Ok(())
    }
}

impl Display for ProjectName {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, f)
    }
}

impl AsRef<str> for ProjectName {
    #[inline]
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for ProjectName {
    #[inline]
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for ProjectName {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        &self.0
    }
}

impl FromStr for ProjectName {
    type Err = CliError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for ProjectName {
    type Error = CliError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for ProjectName {
    type Error = CliError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<ProjectName> for String {
    fn from(name: ProjectName) -> Self {
        name.0
    }
}

// ============================================================================
// DisplayName
// ============================================================================

/// The name an application is shown by (`flui.toml`'s `[app] display_name`):
/// the Apple bundles' `CFBundleDisplayName`, the Linux desktop entry's
/// `Name`, the Android launcher label and the web page's title. Free text of
/// 1 to [`DisplayName::MAX_CHARS`] characters, not only white space (which
/// shows as no name), none a control character or one an XML file cannot
/// carry; each writer escapes it for its format.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct DisplayName(String);

impl DisplayName {
    /// The most characters a display name holds: more than any launcher or
    /// title bar shows whole.
    pub(crate) const MAX_CHARS: usize = 64;

    /// Check `name` as a display name.
    ///
    /// # Errors
    ///
    /// [`CliError::InvalidConfig`] naming the rule `name` breaks.
    pub(crate) fn try_new(name: impl Into<String>) -> CliResult<Self> {
        let name = name.into();
        if (1..=Self::MAX_CHARS).contains(&name.chars().count())
            && !name.trim().is_empty()
            && crate::build::util::xml::is_xml_name_text(&name)
        {
            Ok(Self(name))
        } else {
            Err(CliError::InvalidConfig {
                file: "flui.toml".to_owned(),
                reason: format!(
                    "`[app] display_name = \"{}\"`: a display name is 1 to {} characters, not only \
                     white space, with no control character and no U+FFFE or U+FFFF",
                    name.escape_debug(),
                    Self::MAX_CHARS
                ),
            })
        }
    }

    /// The name as written.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for DisplayName {
    type Error = CliError;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::try_new(name)
    }
}

impl From<DisplayName> for String {
    fn from(name: DisplayName) -> Self {
        name.0
    }
}

// ============================================================================
// OrganizationId
// ============================================================================

/// A validated organization identifier in reverse domain notation.
///
/// Organization IDs should be in reverse domain notation (e.g., "com.example").
/// They are used to generate unique application identifiers for mobile platforms.
///
/// # Implements
///
/// - `Debug`, `Clone`, `PartialEq`, `Eq`, `Hash`
/// - `Default` (defaults to "com.example")
/// - `Display`
/// - `AsRef<str>`, `Borrow<str>`
/// - `FromStr`, `TryFrom<String>`, `TryFrom<&str>`
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub(crate) struct OrganizationId(String);

impl OrganizationId {
    /// Create a new organization identifier.
    ///
    /// The identifier should be in reverse domain notation (e.g., "com.example").
    ///
    /// # Errors
    ///
    /// Returns an error if the identifier:
    /// - Is empty
    /// - Has empty segments (e.g., "com..example")
    /// - Contains non-alphanumeric characters (except underscores)
    pub(crate) fn new(org: impl Into<String>) -> CliResult<Self> {
        let org = org.into();
        Self::validate(&org)?;
        Ok(Self(org))
    }

    /// Get the organization ID as a string slice.
    #[inline]
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }

    fn validate(org: &str) -> CliResult<()> {
        if org.is_empty() {
            return Err(CliError::InvalidOrganizationId {
                id: org.to_string(),
                reason: "Organization ID cannot be empty".to_string(),
            });
        }

        for part in org.split('.') {
            if part.is_empty() {
                return Err(CliError::InvalidOrganizationId {
                    id: org.to_string(),
                    reason: "Organization ID has empty segment".to_string(),
                });
            }

            if !part.chars().all(|c| c.is_alphanumeric() || c == '_') {
                return Err(CliError::InvalidOrganizationId {
                    id: org.to_string(),
                    reason: "Organization ID segments must be alphanumeric".to_string(),
                });
            }
        }

        Ok(())
    }
}

impl Default for OrganizationId {
    /// Returns the default organization ID: "com.example"
    fn default() -> Self {
        Self("com.example".to_string())
    }
}

impl Display for OrganizationId {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, f)
    }
}

impl AsRef<str> for OrganizationId {
    #[inline]
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for OrganizationId {
    #[inline]
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for OrganizationId {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        &self.0
    }
}

impl FromStr for OrganizationId {
    type Err = CliError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<String> for OrganizationId {
    type Error = CliError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for OrganizationId {
    type Error = CliError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<OrganizationId> for String {
    fn from(org: OrganizationId) -> Self {
        org.0
    }
}

// ============================================================================
// ProjectPath
// ============================================================================

/// A validated project path.
///
/// Wraps a `PathBuf` with validation to ensure the path is suitable for
/// project creation (i.e., the directory doesn't already exist).
///
/// # Implements
///
/// - `Debug`, `Clone`, `PartialEq`, `Eq`
/// - `Display` - shows the path
/// - `AsRef<Path>`
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct ProjectPath(PathBuf);

impl ProjectPath {
    /// Create a new project path from a name, optionally within a base directory.
    ///
    /// # Arguments
    ///
    /// * `name` - The validated project name
    /// * `base` - Optional base directory (defaults to current directory)
    ///
    /// # Errors
    ///
    /// Returns `CliError::DirectoryExists` if the resulting path already exists.
    pub(crate) fn new(name: &ProjectName, base: Option<PathBuf>) -> CliResult<Self> {
        let path = if let Some(base) = base {
            base.join(name.as_str())
        } else {
            PathBuf::from(name.as_str())
        };

        if path.exists() {
            return Err(CliError::DirectoryExists { path });
        }

        Ok(Self(path))
    }

    /// Get a reference to the underlying path.
    #[inline]
    #[must_use]
    pub(crate) fn as_path(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for ProjectPath {
    #[inline]
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Deref for ProjectPath {
    type Target = Path;

    #[inline]
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Display for ProjectPath {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.display())
    }
}

impl From<ProjectPath> for PathBuf {
    fn from(path: ProjectPath) -> Self {
        path.0
    }
}
