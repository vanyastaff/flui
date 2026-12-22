//! The application's icon: the one PNG `flui.toml` names, from which a
//! package takes the sizes its platform shows.
//!
//! ```toml
//! [app]
//! icon = "assets/icon.png"   # relative to flui.toml: 1024x1024 pixels, opaque
//! ```
//!
//! An iOS bundle carries it as an asset catalog, which App Store Connect asks
//! of every upload (`apple_icon`). The size is the one the App Store shows,
//! the largest any platform asks for, so each smaller one is scaled down from
//! it. It is opaque: the App Store refuses an icon with an alpha channel, and
//! each platform cuts its own shape.

use std::path::Path;

use crate::build::error::{BuildError, BuildResult};
use crate::build::util::png;

/// The pixels of the icon's width and of its height.
pub(crate) const SIDE: u32 = 1024;

/// The most bytes the icon file may take: four bytes a pixel, more than a PNG
/// of its size compresses to, with room for its metadata.
const MAX_BYTES: u64 = 5 * 1024 * 1024;

/// The application's icon, read and checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppIcon {
    /// The PNG file's bytes: [`SIDE`] pixels square, opaque.
    png: Vec<u8>,
}

impl AppIcon {
    /// The icon `flui.toml` in `project_dir` names as `named`, relative to it
    /// unless absolute.
    ///
    /// # Errors
    ///
    /// [`BuildError::InvalidConfig`] naming `[app] icon` for a file that is
    /// missing, is not a PNG of at most 5 MiB, is not 1024 pixels square, or
    /// may hold a transparent pixel.
    pub(crate) fn read(project_dir: &Path, named: &Path) -> BuildResult<Self> {
        let path = project_dir.join(named);
        let refuse = |reason: String| {
            BuildError::invalid_config("[app] icon", format!("{}: {reason}", path.display()))
        };
        let png = png::read(&path, MAX_BYTES)
            .map_err(refuse)?
            .ok_or_else(|| refuse("there is no such file".to_owned()))?;
        let header = png::Header::of(&png)
            .expect("BUG: `png::read` gives only bytes that start with a PNG header");
        if (header.width, header.height) != (SIDE, SIDE) {
            return Err(refuse(format!(
                "it is {}x{} pixels; an application icon is {SIDE}x{SIDE}",
                header.width, header.height
            )));
        }
        if png::has_transparency(&png) {
            return Err(refuse(
                "it has an alpha channel, which the App Store refuses in an icon: save it opaque"
                    .to_owned(),
            ));
        }
        Ok(Self { png })
    }

    /// Write the icon's PNG at `path`.
    pub(crate) fn write(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, &self.png)
    }
}

/// An icon [`AppIcon::read`] takes, for a test that packages one.
#[cfg(test)]
pub(crate) fn sample() -> AppIcon {
    AppIcon {
        png: png::header_only(SIDE, SIDE, 2, &[b"IDAT"]),
    }
}

#[cfg(test)]
mod tests {
    use super::{AppIcon, MAX_BYTES, SIDE};
    use crate::build::util::png::header_only;
    use std::path::Path;

    /// Every refusal names `[app] icon` and the file, and says what is wrong
    /// with it; an opaque PNG of the App Store's size is taken as it is.
    #[test]
    fn an_icon_is_an_opaque_png_of_the_stores_size() {
        const RGB: u8 = 2;
        const RGBA: u8 = 6;
        let project = tempfile::tempdir().expect("a project");
        let named = Path::new("icon.png");
        let read = || AppIcon::read(project.path(), named);
        let refused = |reason: &str| {
            let error = read().expect_err(reason).to_string();
            assert!(
                error.contains("[app] icon")
                    && error.contains("icon.png")
                    && error.contains(reason),
                "{reason}: {error}"
            );
        };
        refused("there is no such file");

        let good = header_only(SIDE, SIDE, RGB, &[b"IDAT"]);
        let mut oversized = good.clone();
        oversized.resize(usize::try_from(MAX_BYTES).expect("5 MiB") + 1, 0);
        for (bytes, reason) in [
            (b"GIF89a".to_vec(), "not a PNG file"),
            (header_only(SIDE, SIDE - 1, RGB, &[]), "it is 1024x1023"),
            (header_only(512, 512, RGB, &[]), "it is 512x512"),
            (header_only(SIDE, SIDE, RGBA, &[]), "alpha channel"),
            (
                header_only(SIDE, SIDE, RGB, &[b"tRNS", b"IDAT"]),
                "alpha channel",
            ),
            (oversized, "above the"),
        ] {
            std::fs::write(project.path().join(named), bytes).expect("an icon");
            refused(reason);
        }

        std::fs::write(project.path().join(named), &good).expect("an icon");
        let icon = read().expect("an icon");
        let copy = project.path().join("copy.png");
        icon.write(&copy).expect("written");
        assert_eq!(std::fs::read(copy).expect("the copy"), good);
    }
}
