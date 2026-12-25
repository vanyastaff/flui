//! The logos a package's manifest names: the project's own PNG files under
//! `platforms/windows/Assets`, else FLUI's.

use std::path::{Path, PathBuf};

use super::Error;
use crate::build::util::png;

/// The directory of the layout, and of the project's `platforms/windows`,
/// that holds the logos.
pub(super) const LOGO_DIR: &str = "Assets";

/// The largest logo file read: a 150x150 PNG is a few kilobytes, so a larger
/// file is not a logo.
const MAX_LOGO_BYTES: u64 = 1024 * 1024;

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
    pub(super) fn default_png(self) -> &'static [u8] {
        match self {
            Self::Store => include_bytes!("../../templates/windows/StoreLogo.png"),
            Self::Square150 => include_bytes!("../../templates/windows/Square150x150Logo.png"),
            Self::Square44 => include_bytes!("../../templates/windows/Square44x44Logo.png"),
        }
    }

    /// The path the manifest names the logo by, relative to the layout.
    pub(super) fn manifest_path(self) -> String {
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

/// A logo read and checked, ready to stage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogoFile {
    pub(crate) logo: Logo,
    pub(crate) source: LogoSource,
    pub(super) bytes: Vec<u8>,
}

/// The directory of a project's own logos, relative to `flui.toml`.
pub(crate) fn project_logo_dir(project_dir: &Path) -> PathBuf {
    project_dir.join("platforms").join("windows").join(LOGO_DIR)
}

/// Every logo of the project in `project_dir`: its own where it has the
/// file, FLUI's otherwise.
///
/// # Errors
///
/// [`Error::Logo`] for a project logo that is not a file, is a symbolic
/// link to nothing, is larger than 1 MiB, cannot be read, or does not start
/// with a PNG's signature and its `IHDR` chunk.
pub(crate) fn read_logos(project_dir: &Path) -> Result<Vec<LogoFile>, Error> {
    Logo::ALL
        .into_iter()
        .map(|logo| {
            let path = project_logo_dir(project_dir).join(logo.file_name());
            let own = png::read(&path, MAX_LOGO_BYTES).map_err(|reason| Error::Logo {
                path: path.clone(),
                reason,
            })?;
            Ok(match own {
                Some(bytes) => LogoFile {
                    logo,
                    source: LogoSource::Project,
                    bytes,
                },
                None => LogoFile {
                    logo,
                    source: LogoSource::Default,
                    bytes: logo.default_png().to_vec(),
                },
            })
        })
        .collect()
}
