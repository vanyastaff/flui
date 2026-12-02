//! The manifest `flui run` writes for a staged image: which file to load, and the version it
//! minted for it (ADR-0393 §2).
//!
//! `flui run` writes it in the process's staging directory after it stages an image of the
//! application (ADR-0394 §1, `ImageReloadHook` under the `host-hook` feature), in one atomic
//! replacement, and the loader reads it before each load. The CLI is published without this
//! package, so it writes the same JSON with a private struct of its own, and its test
//! `the_image_manifest_is_the_one_flui_hot_reload_reads` reads what it wrote through
//! [`BuildManifest::read_file`]: this type is the one statement of the format.

use std::{
    io,
    path::{Path, PathBuf},
};

use flui_sdk::view::dev_reload::{CodeVersion, LayoutEpoch, Revision};
use serde::{Deserialize, Serialize};

/// The manifest `flui run` writes for a staged image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildManifest {
    /// The staged file to load.
    path: PathBuf,
    /// The build's `LayoutEpoch`, as its integer.
    layout: u64,
    /// The build's `Revision`, as its integer.
    revision: u64,
}

impl BuildManifest {
    /// The manifest naming the staged image `path` and the version minted
    /// for it.
    #[must_use]
    pub fn new(path: PathBuf, version: CodeVersion) -> Self {
        Self {
            path,
            layout: version.layout.get(),
            revision: version.revision.get(),
        }
    }

    /// The staged file to load.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read the manifest at `path`. `Ok(None)` when there is none.
    ///
    /// # Errors
    ///
    /// The manifest exists but cannot be read, or is not this format.
    pub fn read_file(path: &Path) -> io::Result<Option<Self>> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        serde_json::from_slice::<Self>(&bytes)
            .map(Some)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    /// The version this manifest names; `None` when a field is zero, which
    /// no tool mints.
    #[must_use]
    pub fn version(&self) -> Option<CodeVersion> {
        Some(CodeVersion::new(
            LayoutEpoch::try_new(self.layout)?,
            Revision::try_new(self.revision)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_reads_back_with_its_version() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("image.json");
        assert_eq!(BuildManifest::read_file(&path).expect("no manifest"), None);

        let manifest = BuildManifest::new(
            dir.path().join("libapp-image-1.so"),
            CodeVersion::new(
                LayoutEpoch::try_new(1).expect("not zero"),
                Revision::try_new(2).expect("not zero"),
            ),
        );
        let zero_revision = BuildManifest {
            revision: 0,
            ..manifest.clone()
        };
        let json = serde_json::to_vec(&manifest).expect("a manifest serializes");
        std::fs::write(&path, json).expect("the manifest is written");
        let read = BuildManifest::read_file(&path)
            .expect("the manifest reads")
            .expect("the manifest is there");
        assert_eq!(read, manifest);
        let version = read.version().expect("both fields are non-zero");
        assert_eq!((version.layout.get(), version.revision.get()), (1, 2));

        std::fs::write(&path, dir.path().as_os_str().as_encoded_bytes())
            .expect("an older plain-path manifest is written");
        assert!(
            BuildManifest::read_file(&path).is_err(),
            "the plain-path form of earlier releases is refused"
        );
        assert_eq!(zero_revision.version(), None, "no tool mints a zero");
    }
}
