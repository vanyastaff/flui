//! The `.ipa` of an iOS application: the archive App Store Connect, TestFlight
//! and a device management server take, the signed `.app` under `Payload/`.
//!
//! The bundle goes in as it was signed: every file's bytes, its permissions,
//! and each symbolic link as a link. Xcode's exporter makes the same archive
//! from an `.xcarchive`, which a build without an Xcode project has none of.

use std::fs::{self, File};
use std::io::BufReader;
use std::path::Path;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::build::error::{BuildError, BuildResult};

/// The directory of the archive that holds the bundle.
const PAYLOAD: &str = "Payload";

/// Write the archive of the bundle at `app` to `output`, replacing an earlier
/// one only once the whole archive is written. Gives its size.
///
/// # Errors
///
/// The bundle has no UTF-8 name, one of its entries cannot be read, or the
/// archive cannot be written.
pub(crate) fn write(app: &Path, output: &Path) -> BuildResult<u64> {
    let name = utf8_name(app)?;
    let parent = output.parent().unwrap_or(Path::new("."));
    let mut staged = staged_file(parent)?;
    let mut zip = ZipWriter::new(staged.as_file_mut());
    let failed =
        |error: &zip::result::ZipError| BuildError::Other(format!("{}: {error}", output.display()));
    let mut directories = vec![(app.to_path_buf(), format!("{PAYLOAD}/{name}"))];
    while let Some((directory, entry)) = directories.pop() {
        zip.add_directory(entry.as_str(), options(0o755))
            .map_err(|error| failed(&error))?;
        let mut children = fs::read_dir(&directory)?.collect::<Result<Vec<_>, _>>()?;
        children.sort_by_key(fs::DirEntry::file_name);
        for child in children {
            let path = child.path();
            let entry = format!("{entry}/{}", utf8_name(&path)?);
            let kind = child.file_type()?;
            if kind.is_dir() {
                directories.push((path, entry));
            } else if kind.is_symlink() {
                let target = fs::read_link(&path)?;
                let target = target.to_str().ok_or_else(|| not_utf8(&path))?;
                zip.add_symlink(entry, target, options(0o777))
                    .map_err(|error| failed(&error))?;
            } else {
                let file = File::open(&path)?;
                let metadata = file.metadata()?;
                zip.start_file(
                    entry,
                    options(mode(&metadata)).large_file(metadata.len() > u64::from(u32::MAX)),
                )
                .map_err(|error| failed(&error))?;
                std::io::copy(&mut BufReader::new(file), &mut zip)?;
            }
        }
    }
    zip.finish().map_err(|error| failed(&error))?;
    let size = staged.as_file().metadata()?.len();
    staged.persist(output).map_err(|error| error.error)?;
    Ok(size)
}

/// A file in `parent` with the permissions a file made there gets, which the
/// archive keeps: a temporary file is its owner's alone.
fn staged_file(parent: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o666))
            .tempfile_in(parent)
    }
    #[cfg(not(unix))]
    {
        tempfile::NamedTempFile::new_in(parent)
    }
}

fn options(mode: u32) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(mode)
}

/// The permissions of a staged file. A host without them, where only a test
/// runs this, gives the ones of a file nobody runs.
fn mode(metadata: &fs::Metadata) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o777
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        0o644
    }
}

fn utf8_name(path: &Path) -> BuildResult<&str> {
    path.file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| not_utf8(path))
}

fn not_utf8(path: &Path) -> BuildError {
    BuildError::Other(format!("{} is not a UTF-8 path", path.display()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read as _;
    use std::os::unix::fs::PermissionsExt as _;

    /// The archive holds the bundle under `Payload/` with each file's bytes
    /// and permissions and each link as a link, and replaces an earlier
    /// archive only when it is whole.
    #[test]
    fn the_archive_holds_the_bundle_as_it_was_signed() {
        let dir = tempfile::tempdir().expect("a directory");
        let app = dir.path().join("Notes.app");
        let framework = app.join("Frameworks/Kit.framework");
        fs::create_dir_all(&framework).expect("a framework");
        for (file, bytes, mode) in [
            ("flui_app", "MACHO", 0o755),
            ("Info.plist", "<plist/>", 0o644),
            ("Frameworks/Kit.framework/Kit", "DYLIB", 0o755),
        ] {
            fs::write(app.join(file), bytes).expect(file);
            fs::set_permissions(app.join(file), fs::Permissions::from_mode(mode)).expect(file);
        }
        std::os::unix::fs::symlink("Kit", framework.join("Current")).expect("a link");
        let output = dir.path().join("Notes.ipa");
        fs::write(&output, "the earlier archive").expect("an earlier archive");

        let size = write(&app, &output).expect("the archive");
        assert_eq!(size, fs::metadata(&output).expect("the archive").len());
        // Whoever may read a file this user writes may read the archive, which
        // starts as a temporary file, by default the user's alone.
        let plain = tempfile::tempdir().expect("a directory");
        fs::write(plain.path().join("plain"), "").expect("a file");
        let mode = |path: &Path| fs::metadata(path).expect("a file").permissions().mode();
        assert_eq!(mode(&output), mode(&plain.path().join("plain")));
        let mut zip =
            zip::ZipArchive::new(File::open(&output).expect("the archive")).expect("a ZIP");
        let mut entries = Vec::new();
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).expect("an entry");
            let mut bytes = String::new();
            entry.read_to_string(&mut bytes).expect("its bytes");
            entries.push((
                entry.name().expect("a UTF-8 name").into_owned(),
                entry.unix_mode().expect("a mode"),
                bytes,
            ));
        }
        entries.sort();
        let entry = |name: &str, mode: u32, bytes: &str| (name.to_owned(), mode, bytes.to_owned());
        assert_eq!(
            entries,
            [
                entry("Payload/Notes.app/", 0o040_755, ""),
                entry("Payload/Notes.app/Frameworks/", 0o040_755, ""),
                entry("Payload/Notes.app/Frameworks/Kit.framework/", 0o040_755, ""),
                entry(
                    "Payload/Notes.app/Frameworks/Kit.framework/Current",
                    0o120_777,
                    "Kit"
                ),
                entry(
                    "Payload/Notes.app/Frameworks/Kit.framework/Kit",
                    0o100_755,
                    "DYLIB"
                ),
                entry("Payload/Notes.app/Info.plist", 0o100_644, "<plist/>"),
                entry("Payload/Notes.app/flui_app", 0o100_755, "MACHO"),
            ]
        );

        fs::remove_dir_all(&app).expect("the bundle goes");
        let whole = fs::read(&output).expect("the archive");
        write(&app, &output).expect_err("no bundle to archive");
        assert_eq!(fs::read(&output).expect("the archive"), whole);
        assert_eq!(
            fs::read_dir(dir.path()).expect("the directory").count(),
            1,
            "a failed archive leaves nothing beside the earlier one"
        );
    }
}
