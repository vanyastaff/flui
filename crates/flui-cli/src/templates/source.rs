//! Validated framework dependency sources shared by all project templates.

use crate::error::{CliError, CliResult, ResultExt};
use std::path::Path;

/// The dependency location selected for a generated project.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DependencySource {
    /// Resolve the CLI's framework version from crates.io.
    #[default]
    Registry,
    /// Resolve dependencies from a validated source checkout.
    Local(LocalSource),
}

/// A canonical, UTF-8 FLUI checkout root, constructed only through validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSource {
    root: String,
}

impl DependencySource {
    /// Resolve and validate the selected checkout before writing any output.
    pub fn resolve(local: Option<&Path>) -> CliResult<Self> {
        let Some(path) = local else {
            return Ok(Self::Registry);
        };
        require_utf8(path)?;
        let root = path.canonicalize().with_context(|| {
            format!(
                "Cannot open FLUI source '{}'; use --local=PATH with a FLUI checkout root",
                path.display()
            )
        })?;
        let root_text = require_utf8(&root)?;
        let manifest = read_manifest(&root.join("Cargo.toml"))?;
        if manifest
            .get("package")
            .and_then(|p| p.get("name"))
            .and_then(toml::Value::as_str)
            != Some("flui")
            || manifest
                .get("workspace")
                .and_then(toml::Value::as_table)
                .is_none()
        {
            return Err(CliError::Missing(format!(
                "'{}' is not a FLUI workspace root; use --local=PATH with the checkout containing crates/",
                root.display()
            )));
        }
        let required = [
            ("crates/flui-app", "flui-app"),
            ("crates/flui-view", "flui-view"),
            ("crates/flui-widgets", "flui-widgets"),
        ];
        for (member, name) in required {
            let members = manifest["workspace"]
                .get("members")
                .and_then(toml::Value::as_array);
            if !members
                .is_some_and(|members| members.iter().any(|value| value.as_str() == Some(member)))
            {
                return Err(CliError::Missing(format!(
                    "FLUI source '{}' does not declare workspace member '{member}'",
                    root.display()
                )));
            }
            let crate_manifest = read_manifest(&root.join(member).join("Cargo.toml"))?;
            if crate_manifest
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(toml::Value::as_str)
                != Some(name)
            {
                return Err(CliError::Missing(format!(
                    "FLUI source manifest '{member}/Cargo.toml' must declare package '{name}'"
                )));
            }
        }
        Ok(Self::Local(LocalSource {
            root: root_text.into(),
        }))
    }

    /// Serialize a Cargo dependency value, preserving paths and feature names.
    pub fn dependency(&self, features: &[&str]) -> String {
        render(FRAMEWORK_ON_CRATES_IO, self, features)
    }
}

/// Where a generated project takes FLUI from when `--local` is not given.
///
/// The framework is not on crates.io yet. Until it is, the dependency is the
/// git tag of this CLI's own release (`v<version>`), which the release
/// workflow creates for every `v*` tag, so `flui create` produces a project
/// that builds on the day `cargo install flui-cli` works. Flip it to `true`
/// in the CLI release that follows the framework's first publication;
/// both shapes are pinned by the tests below.
const FRAMEWORK_ON_CRATES_IO: bool = false;

/// `"<version>"` (or `{ version, features }`) when the framework is on
/// crates.io, `{ git = "<repository>", tag = "v<version>" }` until then,
/// `{ path }` for `--local`.
///
/// Targets [`flui_protocol::TRAIN_VERSION`] rather than `flui-cli`'s own
/// `CARGO_PKG_VERSION`, so a CLI patch release (such as `flui-cli 0.1.1`
/// alongside the `0.1.0` framework train) pins the framework's actual version.
fn render(on_crates_io: bool, source: &DependencySource, features: &[&str]) -> String {
    let version = flui_protocol::TRAIN_VERSION;
    if matches!(source, DependencySource::Registry) && on_crates_io && features.is_empty() {
        return toml::Value::String(version.into()).to_string();
    }
    let mut dependency = toml::Table::new();
    match source {
        DependencySource::Registry if on_crates_io => {
            dependency.insert("version".into(), version.into());
        }
        DependencySource::Registry => {
            dependency.insert("git".into(), env!("CARGO_PKG_REPOSITORY").into());
            dependency.insert("tag".into(), format!("v{version}").into());
        }
        DependencySource::Local(source) => {
            dependency.insert("path".into(), source.root.as_str().into());
        }
    }
    if !features.is_empty() {
        dependency.insert(
            "features".into(),
            toml::Value::Array(
                features
                    .iter()
                    .map(|feature| toml::Value::String((*feature).into()))
                    .collect(),
            ),
        );
    }
    toml::Value::Table(dependency).to_string()
}

fn read_manifest(path: &Path) -> CliResult<toml::Table> {
    let text = std::fs::read_to_string(path).with_context(|| {
        format!(
            "Cannot read FLUI source manifest '{}'; use a complete FLUI checkout",
            path.display()
        )
    })?;
    toml::from_str(&text)
        .with_context(|| format!("invalid FLUI source manifest '{}'", path.display()))
}

fn require_utf8(path: &Path) -> CliResult<&str> {
    path.to_str().ok_or_else(|| {
        CliError::Missing("FLUI source path must be UTF-8 to appear in Cargo.toml; move the checkout to a UTF-8 path".into())
    })
}

#[cfg(test)]
mod tests {
    use super::{DependencySource, render};

    #[test]
    fn the_registry_dependency_is_the_release_tag_until_the_framework_is_published() {
        let version = flui_protocol::TRAIN_VERSION;
        assert_ne!(
            version,
            env!("CARGO_PKG_VERSION"),
            "flui-cli 0.1.1-dev ships apart from the 0.1.0-dev train, so templates must pin TRAIN_VERSION"
        );
        let tag = render(false, &DependencySource::Registry, &[]);
        let tag: toml::Table = toml::from_str(&format!("flui = {tag}")).expect("valid TOML");
        assert_eq!(
            tag["flui"]["git"].as_str(),
            Some(env!("CARGO_PKG_REPOSITORY"))
        );
        assert_eq!(
            tag["flui"]["tag"].as_str(),
            Some(format!("v{version}").as_str())
        );

        let published = render(true, &DependencySource::Registry, &[]);
        assert_eq!(published, toml::Value::String(version.into()).to_string());
        let with_features = render(true, &DependencySource::Registry, &["testing"]);
        let with_features: toml::Table =
            toml::from_str(&format!("flui = {with_features}")).expect("valid TOML");
        assert_eq!(with_features["flui"]["version"].as_str(), Some(version));
        assert_eq!(
            with_features["flui"]["features"].as_array().map(Vec::len),
            Some(1)
        );
    }
}
