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
        render(
            FRAMEWORK_ON_CRATES_IO,
            flui_protocol::TRAIN_VERSION,
            self,
            features,
        )
    }
}

/// Where a generated project takes FLUI from when `--local` is not given.
///
/// The framework is not on crates.io yet. Until it is, the dependency is the
/// repository at [`git_reference`], so `flui create` produces a project that
/// builds on the day `cargo install flui-cli` works. Flip it to `true`
/// in the CLI release that follows the framework's first publication;
/// both shapes are pinned by the tests below.
const FRAMEWORK_ON_CRATES_IO: bool = false;

/// `"<version>"` (or `{ version, features }`) when the framework is on
/// crates.io, `{ git = "<repository>", … }` at [`git_reference`] until then,
/// `{ path }` for `--local`.
///
/// `version` is [`flui_protocol::TRAIN_VERSION`] rather than `flui-cli`'s own
/// `CARGO_PKG_VERSION`, so a CLI patch release (such as `flui-cli 0.1.1`
/// alongside the `0.1.0` framework train) pins the framework's actual version.
fn render(
    on_crates_io: bool,
    version: &str,
    source: &DependencySource,
    features: &[&str],
) -> String {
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
            let (key, reference) = git_reference(version);
            dependency.insert(key.into(), reference.into());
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

/// The key and value naming where in the repository the framework of `version` is: the tag
/// the release workflow creates for a release, and `main` for a version between two releases, which
/// has no tag. A CLI built from the repository then makes projects on the framework it is
/// developed with.
fn git_reference(version: &str) -> (&'static str, String) {
    if version.ends_with("-dev") {
        ("branch", "main".to_owned())
    } else {
        ("tag", format!("v{version}"))
    }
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
        let table = |dependency: String| -> toml::Table {
            toml::from_str(&format!("flui = {dependency}")).expect("valid TOML")
        };
        for (version, key, reference) in [
            ("0.2.0", "tag", "v0.2.0"),
            ("0.2.0-beta.1", "tag", "v0.2.0-beta.1"),
            // Between two releases there is no tag to name.
            ("0.2.0-dev", "branch", "main"),
        ] {
            let dependency = table(render(false, version, &DependencySource::Registry, &[]));
            let flui = dependency["flui"].as_table().expect("a table");
            assert_eq!(flui["git"].as_str(), Some(env!("CARGO_PKG_REPOSITORY")));
            assert_eq!(flui[key].as_str(), Some(reference), "{version}");
            assert_eq!(flui.len(), 2, "one reference: {flui}");
        }

        let version = "0.2.0";
        let published = render(true, version, &DependencySource::Registry, &[]);
        assert_eq!(published, toml::Value::String(version.into()).to_string());
        let with_features = table(render(
            true,
            version,
            &DependencySource::Registry,
            &["testing"],
        ));
        assert_eq!(with_features["flui"]["version"].as_str(), Some(version));
        assert_eq!(
            with_features["flui"]["features"].as_array().map(Vec::len),
            Some(1)
        );
    }
}
