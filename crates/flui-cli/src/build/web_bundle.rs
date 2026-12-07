//! A web build's code under a content-addressed directory, `pkg/<hash>/`:
//! the module `wasm-bindgen` wrote with its `.wasm` and snippets, the
//! bootstrap module and the stylesheet. The page names the directory, so a
//! browser or a CDN may keep every file under it for as long as it likes,
//! and only `index.html` has to be revalidated.
//!
//! One hash names the whole directory, so the files inside keep the names
//! `wasm-bindgen` gave them and import each other by relative URL: nothing
//! generated is rewritten. Flutter names each file by its own hash
//! (`computeHashedBasename`, `flutter/flutter@3.50.1`
//! `packages/flutter_tools/lib/src/web/content_hash.dart:60-70`) and so
//! rewrites the `sourceMappingURL` of every script and leaves a `.wasm`'s map
//! unhashed, because the map's name sits in a binary section.

use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use crate::build::web_page::PKG_DIR;

/// Hex digits of the SHA-256 that name a bundle: 64 bits, so the chance that
/// two of `n` builds share a name is about `n² / 2^65` (the birthday bound),
/// one in 2^33 after 65 536 builds.
const HASH_DIGITS: usize = 16;

/// The directory a build fills before its hash is known, inside
/// [`PKG_DIR`] so that sealing it is a rename on one file system.
const STAGING: &str = ".staging";

/// Where a sealed bundle is, relative to the page's base: `pkg/<hash>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BundleDir(String);

impl BundleDir {
    /// The URL path of `file` in the bundle, relative to the page's base.
    #[must_use]
    pub(crate) fn file(&self, file: &str) -> String {
        format!("{}/{file}", self.0)
    }

    /// The bundle `pkg/<hash>` of a hash a test names.
    #[cfg(test)]
    pub(crate) fn fixed(hash: &str) -> Self {
        Self(format!("{PKG_DIR}/{hash}"))
    }

    /// The bundle's path relative to the page's base.
    #[must_use]
    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// The empty directory under `dist`'s [`PKG_DIR`] that a build writes its
/// code into before [`seal`] names it; what an interrupted build left there
/// is removed first.
///
/// # Errors
/// The I/O error that kept the directory from being emptied or made.
pub(crate) fn staging(dist: &Path) -> std::io::Result<PathBuf> {
    let staging = dist.join(PKG_DIR).join(STAGING);
    if staging.exists() {
        std::fs::remove_dir_all(&staging)?;
    }
    std::fs::create_dir_all(&staging)?;
    Ok(staging)
}

/// Names `staging` by the hash of what it holds and moves it to
/// `pkg/<hash>` under `dist`, removing every other entry of [`PKG_DIR`]: the
/// bundles of earlier builds, which the page no longer names. A bundle that
/// is already there holds the same bytes and is kept.
///
/// # Errors
/// The I/O error of a read, a rename or a removal.
pub(crate) fn seal(dist: &Path, staging: &Path) -> std::io::Result<BundleDir> {
    let hash = content_hash(staging)?;
    let pkg = dist.join(PKG_DIR);
    let sealed = pkg.join(&hash);
    if sealed.exists() {
        std::fs::remove_dir_all(staging)?;
    } else {
        std::fs::rename(staging, &sealed)?;
    }
    for entry in std::fs::read_dir(&pkg)? {
        let entry = entry?;
        if entry.file_name() == hash.as_str() {
            continue;
        }
        if entry.file_type()?.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(BundleDir(format!("{PKG_DIR}/{hash}")))
}

/// The first [`HASH_DIGITS`] hex digits of a SHA-256 over every file under
/// `root`, in the byte order of their `/`-joined relative paths, each as its
/// path's length, the path, its content's length and the content. The
/// lengths keep a path from running into the bytes after it, and the order
/// makes the hash the same on every file system.
fn content_hash(root: &Path) -> std::io::Result<String> {
    let mut files = Vec::new();
    collect(root, "", &mut files)?;
    files.sort_unstable_by(|(left, _), (right, _)| left.cmp(right));
    let mut hasher = Sha256::new();
    for (relative, path) in &files {
        let bytes = std::fs::read(path)?;
        hasher.update((relative.len() as u64).to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update((bytes.len() as u64).to_le_bytes());
        hasher.update(&bytes);
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let mut name = String::with_capacity(HASH_DIGITS);
    for byte in &digest[..HASH_DIGITS / 2] {
        use std::fmt::Write as _;
        write!(name, "{byte:02x}").expect("BUG: writing to a String cannot fail");
    }
    Ok(name)
}

/// Every file under `dir`, with its path relative to the bundle's root
/// (`prefix` is `dir`'s). A symbolic link is refused: `wasm-bindgen` writes
/// none, and following one would hash a file outside the bundle.
fn collect(dir: &Path, prefix: &str, files: &mut Vec<(String, PathBuf)>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().into_string().map_err(|name| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("a bundle file name is not UTF-8: {}", name.display()),
            )
        })?;
        let relative = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(&entry.path(), &relative, files)?;
        } else if kind.is_file() {
            files.push((relative, entry.path()));
        } else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("a bundle holds a link: {relative}"),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, bytes: &[u8]) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("a file has a parent")).expect("dir");
        std::fs::write(path, bytes).expect("write");
    }

    fn build(dist: &Path, files: &[(&str, &[u8])]) -> BundleDir {
        let staging = staging(dist).expect("staging");
        for (relative, bytes) in files {
            write(&staging, relative, bytes);
        }
        seal(dist, &staging).expect("seal")
    }

    /// The same files name the same bundle, and a changed byte, a moved file
    /// or bytes moved from a name into a content name another.
    #[test]
    fn a_bundle_is_named_by_every_byte_and_path() {
        let dist = tempfile::tempdir().expect("tempdir");
        let first = build(
            dist.path(),
            &[("app.js", b"js"), ("snippets/a/inline0.js", b"x")],
        );
        assert!(first.as_str().starts_with("pkg/"));
        assert_eq!(first.as_str().len(), "pkg/".len() + HASH_DIGITS);
        assert!(dist.path().join(first.file("app.js")).is_file());
        assert!(
            dist.path()
                .join(first.file("snippets/a/inline0.js"))
                .is_file()
        );

        let again = build(
            dist.path(),
            &[("snippets/a/inline0.js", b"x"), ("app.js", b"js")],
        );
        assert_eq!(again, first, "the order files are written in");

        for (why, files) in [
            (
                "a changed byte",
                [("app.js", &b"jS"[..]), ("snippets/a/inline0.js", b"x")],
            ),
            (
                "a moved file",
                [("app.js", b"js"), ("snippets/b/inline0.js", b"x")],
            ),
            (
                "a byte moved from the content to the name",
                [("app.j", b"sjs"), ("snippets/a/inline0.js", b"x")],
            ),
        ] {
            assert_ne!(build(dist.path(), &files), first, "{why}");
        }
    }

    /// A build leaves one bundle, the one its page names; an earlier build's
    /// bundle and an interrupted build's staging are removed.
    #[test]
    fn a_build_leaves_only_its_own_bundle() {
        let dist = tempfile::tempdir().expect("tempdir");
        let old = build(dist.path(), &[("app.js", b"old")]);
        std::fs::create_dir_all(dist.path().join(PKG_DIR).join(STAGING)).expect("staging");
        write(&dist.path().join(PKG_DIR).join(STAGING), "left.js", b"left");
        let new = build(dist.path(), &[("app.js", b"new")]);
        let left: Vec<_> = std::fs::read_dir(dist.path().join(PKG_DIR))
            .expect("pkg")
            .map(|entry| entry.expect("entry").file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
        assert!(dist.path().join(new.as_str()).is_dir());
        assert!(!dist.path().join(old.as_str()).exists());

        let same = build(dist.path(), &[("app.js", b"new")]);
        assert_eq!(same, new, "a rebuild of the same bytes keeps its bundle");
        assert_eq!(
            std::fs::read(dist.path().join(same.file("app.js"))).expect("read"),
            b"new"
        );
    }
}
