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

    /// The hash that names the bundle.
    #[must_use]
    pub(crate) fn hash(&self) -> &str {
        self.0
            .rsplit('/')
            .next()
            .expect("BUG: a bundle path has a last segment")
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
/// `pkg/<hash>` under `dist`. A bundle of that name that is already there is
/// kept when it hashes the same (a rebuild of the same code) and replaced
/// when it does not (one an interrupted build left part of).
///
/// Nothing else is removed: the earlier bundle stays, so the page already
/// served keeps working until the new page names this bundle, and
/// [`prune`] removes it once the build has written everything.
///
/// # Errors
/// The I/O error of a read, a rename or a removal.
pub(crate) fn seal(dist: &Path, staging: &Path) -> std::io::Result<BundleDir> {
    let hash = content_hash(staging)?;
    let sealed = dist.join(PKG_DIR).join(&hash);
    if sealed.is_dir() && content_hash(&sealed)? == hash {
        std::fs::remove_dir_all(staging)?;
    } else {
        if std::fs::symlink_metadata(&sealed).is_ok() {
            remove_entry(&sealed)?;
        }
        std::fs::rename(staging, &sealed)?;
    }
    Ok(BundleDir(format!("{PKG_DIR}/{hash}")))
}

/// Removes from `dist`'s [`PKG_DIR`] the bundles other than `keep` and an
/// interrupted build's staging: the entries whose names this module makes.
/// Anything else a user keeps there stays. Called after the page that names
/// `keep` is written, so a failed build leaves the page it replaced whole.
///
/// # Errors
/// The I/O error of a removal.
pub(crate) fn prune(dist: &Path, keep: &BundleDir) -> std::io::Result<()> {
    for entry in std::fs::read_dir(dist.join(PKG_DIR))? {
        let entry = entry?;
        let path = entry.path();
        let made_here = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name == STAGING || is_bundle_name(name));
        if made_here && entry.file_name().to_str() != Some(keep.hash()) {
            remove_entry(&path)?;
        }
    }
    Ok(())
}

/// Whether `name` is one [`content_hash`] makes: [`HASH_DIGITS`] lowercase
/// hex digits.
fn is_bundle_name(name: &str) -> bool {
    name.len() == HASH_DIGITS
        && name
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Removes `path`, a directory with what it holds or a single file or link.
fn remove_entry(path: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(path)?.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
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

    /// Sealing removes nothing; pruning after the page is written leaves the
    /// new bundle and what a user keeps in `pkg/`, and removes an earlier
    /// build's bundle and an interrupted build's staging. Staging starts
    /// empty, so what an interrupted build left is not hashed.
    #[test]
    fn a_build_leaves_only_its_own_bundle_and_the_users_files() {
        let dist = tempfile::tempdir().expect("tempdir");
        let pkg = dist.path().join(PKG_DIR);
        let old = build(dist.path(), &[("app.js", b"old")]);
        write(&pkg, "vendor.js", b"kept");
        write(&pkg, "notes/readme.txt", b"kept");
        write(&pkg.join(STAGING), "left.js", b"left");

        let new = build(dist.path(), &[("app.js", b"new")]);
        assert!(
            !dist.path().join(new.file("left.js")).exists(),
            "staging starts empty"
        );
        assert!(
            dist.path().join(old.as_str()).is_dir(),
            "sealing removes nothing"
        );

        // An interrupted build after this one, and a stray file with a bundle's name.
        write(&pkg.join(STAGING), "partial.js", b"partial");
        write(&pkg, "fedcba9876543210", b"stray");

        prune(dist.path(), &new).expect("prune");
        let mut left: Vec<_> = std::fs::read_dir(&pkg)
            .expect("pkg")
            .map(|entry| {
                entry
                    .expect("entry")
                    .file_name()
                    .into_string()
                    .expect("utf-8")
            })
            .collect();
        left.sort_unstable();
        assert_eq!(left, [new.hash(), "notes", "vendor.js"]);

        let same = build(dist.path(), &[("app.js", b"new")]);
        assert_eq!(same, new, "a rebuild of the same bytes keeps its bundle");
        assert_eq!(
            std::fs::read(dist.path().join(same.file("app.js"))).expect("read"),
            b"new"
        );
    }

    /// A bundle of the right name that an interrupted build left part of is
    /// replaced, not trusted.
    #[test]
    fn a_partial_bundle_of_the_same_name_is_replaced() {
        let dist = tempfile::tempdir().expect("tempdir");
        let whole = build(dist.path(), &[("app.js", b"js"), ("app_bg.wasm", b"wasm")]);
        std::fs::remove_file(dist.path().join(whole.file("app_bg.wasm"))).expect("remove");
        let again = build(dist.path(), &[("app.js", b"js"), ("app_bg.wasm", b"wasm")]);
        assert_eq!(again, whole);
        assert_eq!(
            std::fs::read(dist.path().join(again.file("app_bg.wasm"))).expect("read"),
            b"wasm"
        );
    }

    /// The hash is the documented encoding: files in the byte order of their
    /// paths, each as its path's length, the path, its content's length and
    /// the content, little-endian `u64` lengths.
    #[test]
    fn the_hash_is_the_length_prefixed_sorted_encoding() {
        let dist = tempfile::tempdir().expect("tempdir");
        let files: [(&str, &[u8]); 3] = [("b.js", b"bb"), ("a/z.js", b"z"), ("a.js", b"")];
        let bundle = build(dist.path(), &files);
        let mut sorted = files;
        sorted.sort_unstable_by_key(|(path, _)| *path);
        let mut hasher = Sha256::new();
        for (path, bytes) in sorted {
            hasher.update((path.len() as u64).to_le_bytes());
            hasher.update(path.as_bytes());
            hasher.update((bytes.len() as u64).to_le_bytes());
            hasher.update(bytes);
        }
        let digest: [u8; 32] = hasher.finalize().into();
        let expected = digest[..HASH_DIGITS / 2]
            .iter()
            .fold(String::new(), |mut text, byte| {
                use std::fmt::Write as _;
                write!(text, "{byte:02x}").expect("a String takes a write");
                text
            });
        assert_eq!(bundle.hash(), expected);
        assert!(is_bundle_name(&expected));
        assert!(
            !is_bundle_name("0123456789ABCDEF"),
            "upper case is not a hash"
        );
        assert!(!is_bundle_name("0123456789abcde"), "nor a short name");
        assert!(!is_bundle_name("0123456789abcdeg"), "nor a non-hex digit");
    }

    /// A link in the bundle is refused rather than followed out of it.
    #[cfg(unix)]
    #[test]
    fn a_link_in_the_bundle_is_refused() {
        let dist = tempfile::tempdir().expect("tempdir");
        let staging = staging(dist.path()).expect("staging");
        std::os::unix::fs::symlink("/etc/hostname", staging.join("app.js")).expect("link");
        let error = seal(dist.path(), &staging).expect_err("a link is refused");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
