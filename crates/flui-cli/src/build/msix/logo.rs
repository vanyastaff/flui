//! The logos a package's manifest names: the project's own PNG files under
//! `platforms/windows/Assets`, else FLUI's.

use std::io::Read as _;
use std::path::{Path, PathBuf};

use super::Error;

/// The directory of the layout, and of the project's `platforms/windows`,
/// that holds the logos.
pub(super) const LOGO_DIR: &str = "Assets";

/// The largest logo file read: a 150x150 PNG is a few kilobytes, so a larger
/// file is not a logo.
const MAX_LOGO_BYTES: u64 = 1024 * 1024;

/// The eight bytes every PNG file starts with.
pub(super) const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
/// The bytes of a PNG's first chunk, `IHDR`: its length (13), its type, its
/// 13 bytes of data and its CRC.
const IHDR_CHUNK_BYTES: usize = 4 + 4 + 13 + 4;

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
            Ok(match read_project_logo(&path)? {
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

/// The checked bytes of the logo at `path`; `None` when there is none.
fn read_project_logo(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    let refuse = |reason: String| Error::Logo {
        path: path.to_path_buf(),
        reason,
    };
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        // A symbolic link to nothing names a logo the project meant to
        // have, so it is refused rather than replaced by FLUI's.
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return match std::fs::symlink_metadata(path) {
                Ok(_) => Err(refuse(format!(
                    "it is a symbolic link to {}, which does not exist",
                    std::fs::read_link(path).map_or_else(
                        |_| "a path".to_owned(),
                        |target| target.display().to_string()
                    )
                ))),
                Err(_) => Ok(None),
            };
        }
        Err(error) => return Err(refuse(error.to_string())),
    };
    if !metadata.is_file() {
        return Err(refuse("it is not a file".to_owned()));
    }
    if metadata.len() > MAX_LOGO_BYTES {
        return Err(refuse(format!(
            "it is {} bytes, above the {MAX_LOGO_BYTES} a logo may take",
            metadata.len()
        )));
    }
    // The file may grow between the two reads: at most one byte past the
    // limit is read, which the check below refuses.
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_LOGO_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|error| refuse(error.to_string()))?;
    if u64::try_from(bytes.len()).map_or(true, |len| len > MAX_LOGO_BYTES) {
        return Err(refuse(format!(
            "it is above the {MAX_LOGO_BYTES} bytes a logo may take"
        )));
    }
    if !is_png(&bytes) {
        return Err(refuse(
            "it is not a PNG file: no PNG signature followed by an IHDR chunk".to_owned(),
        ));
    }
    Ok(Some(bytes))
}

/// Whether `bytes` start as a PNG does: the signature, then the 13-byte
/// `IHDR` chunk whole.
fn is_png(bytes: &[u8]) -> bool {
    let Some(after_signature) = bytes.strip_prefix(&PNG_SIGNATURE) else {
        return false;
    };
    after_signature.len() >= IHDR_CHUNK_BYTES
        && after_signature[..4] == 13_u32.to_be_bytes()
        && &after_signature[4..8] == b"IHDR"
}
