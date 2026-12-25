//! What an optimized build of an application learned of how it runs: the profile its tests left.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use crate::build::error::{BuildError, BuildResult};
use crate::compiler_stand_in::StandIn;

/// Has the compiler optimize every crate by itself in one piece: which functions of a crate stand in
/// one piece decides what a profile calls them.
const PIECES: &str = "profile.release.codegen-units=1";

/// A profile, and how cargo is to build the application by it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Guide {
    profile: PathBuf,
    built_into: PathBuf,
    stand_in: StandIn,
}

impl Guide {
    /// Of the counts `profile`, as the compiler reads them, for a build into a directory of its own in
    /// `directory`. The file they are kept in there is named by what it holds, since cargo looks into
    /// no file a flag names: another profile is another flag, and builds the crates anew.
    ///
    /// # Errors
    ///
    /// The file that cannot be written, or whose path is not Unicode.
    pub(crate) fn try_new(
        profile: &[u8],
        directory: &Path,
        stand_in: StandIn,
    ) -> BuildResult<Self> {
        const EXTENSION: &str = "profdata";
        for earlier in std::fs::read_dir(directory)? {
            let earlier = earlier?.path();
            if earlier.extension().is_some_and(|of| of == EXTENSION) {
                std::fs::remove_file(earlier)?;
            }
        }
        let digest: [u8; 32] = Sha256::digest(profile).into();
        let (short, _) = digest.split_first_chunk().unwrap_or((&[0; 8], &[]));
        let name = format!("{:016x}", u64::from_be_bytes(*short));
        let file = directory.join(name).with_extension(EXTENSION);
        if file.to_str().is_none() {
            return Err(BuildError::invalid_config(
                "the target directory",
                format!("{} is not Unicode", file.display()),
            ));
        }
        std::fs::write(&file, profile)?;
        Ok(Self {
            profile: file,
            built_into: directory.join("application"),
            stand_in,
        })
    }

    /// The flags of the compiler that count, for the build the profile is of.
    pub(crate) fn counting_flags() -> [String; 1] {
        ["-Cprofile-generate".to_owned()]
    }

    /// The flags of the compiler that read the profile.
    pub(crate) fn flags(&self) -> [String; 2] {
        [
            format!("-Cprofile-use={}", self.profile.display()),
            // The features of the testing kit change a few functions of FLUI. They are optimized as
            // without a profile, and nobody who builds an app can do anything about it.
            "-Cllvm-args=-no-pgo-warn-mismatch".to_owned(),
        ]
    }

    /// The arguments of a cargo that builds into `directory` so that a profile of one build is of the
    /// other too.
    pub(crate) fn arguments_into(directory: &Path) -> [String; 4] {
        [
            "--target-dir".to_owned(),
            directory.display().to_string(),
            "--config".to_owned(),
            PIECES.to_owned(),
        ]
    }

    /// The arguments of the cargo that builds the application.
    pub(crate) fn arguments(&self) -> [String; 4] {
        Self::arguments_into(&self.built_into)
    }

    /// Its variables.
    pub(crate) fn variables(&self) -> impl Iterator<Item = (&'static str, OsString)> {
        self.stand_in.variables()
    }
}
