//! The files behind the pictures an application copied (`FluiClips` serves
//! them): one folder a copy, one file a media type, in the application's
//! cache. Android deletes the cache when the device runs out of room, and
//! the next copy removes what the one before it left.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::hash::{BuildHasher as _, Hasher as _};
use std::io;
use std::path::PathBuf;

use flui_platform::ClipboardEntryId;

use super::formats::Media;
use crate::host::ExpiredEntry;

/// The longest name of a file, in bytes, on the file systems Android uses.
const MAX_FILE_NAME: usize = 255;

/// Where the copies are kept and the authority they are served under.
#[derive(Debug)]
pub(super) struct Copies {
    pub(super) folder: PathBuf,
    pub(super) authority: String,
}

/// A copy's files, written.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Copy {
    /// The copy's folder in [`Copies::folder`].
    name: String,
    /// What the copy is served under: one URI, whose reader names the type it
    /// wants, since the types are forms of one thing.
    pub(super) uri: String,
    /// The files' media types, in the order they were offered; empty where
    /// none has a name a file takes.
    pub(super) types: Vec<String>,
}

impl Copies {
    /// Write `media`, a file each. A type too long for a file's name, or one
    /// that is no `type/subtype`, is left out; a copy of none has no folder.
    ///
    /// # Errors
    ///
    /// The first that could not be written; none of the copy is left.
    pub(super) fn store(&self, media: &[Media]) -> io::Result<Copy> {
        let name = fresh_name();
        let folder = self.folder.join(&name);
        let mut types = Vec::with_capacity(media.len());
        for (mime, bytes) in media {
            // The number keeps the order: `FluiClips` answers a reader that
            // names no type with the first.
            let file = format!("{:04}-{}", types.len(), percent_encoded(mime.as_str()));
            if file.len() > MAX_FILE_NAME || !mime.as_str().contains('/') {
                tracing::warn!(
                    len = file.len(),
                    "a clipboard format has no name a file takes"
                );
                continue;
            }
            if types.is_empty() {
                std::fs::create_dir_all(&folder)?;
            }
            if let Err(error) = std::fs::write(folder.join(&file), bytes) {
                let _ = std::fs::remove_dir_all(&folder);
                return Err(error);
            }
            types.push(mime.as_str().to_owned());
        }
        let uri = format!("content://{}/{name}", self.authority);
        Ok(Copy { name, uri, types })
    }

    /// Remove the copy `name` names, which no clip needs.
    fn remove(&self, name: &str) {
        if let Err(error) = std::fs::remove_dir_all(self.folder.join(name)) {
            tracing::debug!(%error, "a copy's files stay");
        }
    }

    /// Remove every copy but the one `kept` names. What cannot be removed
    /// now is with the next copy.
    fn keep_only(&self, kept: Option<&str>) {
        let Ok(copies) = std::fs::read_dir(&self.folder) else {
            return;
        };
        for copy in copies.flatten() {
            if kept.is_none_or(|kept| copy.file_name() != kept)
                && let Err(error) = std::fs::remove_dir_all(copy.path())
            {
                tracing::debug!(%error, "an earlier copy's files stay");
            }
        }
    }
}

/// The application's copies as its writes and the clipboard's clip follow one
/// another. A copy is removed once its clip is replaced, once a clip that does
/// not name it is seen, and at the time its expiring write set, whatever the
/// clipboard holds by then.
#[derive(Debug)]
pub(super) struct ServedCopies {
    copies: Copies,
    /// Whether the folder holds no copy but [`Self::landed`], as far as this
    /// process knows: an earlier one may have left some.
    swept: bool,
    /// The copy the clip names.
    landed: Option<String>,
    /// The copy an expiring write landed.
    expiring: Option<(ClipboardEntryId, String)>,
}

impl ServedCopies {
    pub(super) fn new(folder: PathBuf, authority: String) -> Self {
        Self {
            copies: Copies { folder, authority },
            swept: false,
            landed: None,
            expiring: None,
        }
    }

    /// Write `media` for a clip about to be set ([`Copies::store`]).
    ///
    /// # Errors
    ///
    /// The first file that could not be written.
    pub(super) fn store(&self, media: &[Media]) -> io::Result<Copy> {
        self.copies.store(media)
    }

    /// The clip was refused, so `copy` is nobody's.
    pub(super) fn refused(&self, copy: &Copy) {
        self.copies.remove(&copy.name);
    }

    /// A clip of this application landed, naming `copy`, as the expiring
    /// `entry` where it is one.
    pub(super) fn landed(&mut self, copy: Option<Copy>, entry: Option<ClipboardEntryId>) {
        self.keep(copy.map(|copy| copy.name));
        self.expiring = entry.zip(self.landed.clone());
    }

    /// The clipboard's clip carries `uris`, whoever wrote it.
    pub(super) fn seen(&mut self, uris: &[String]) {
        let ours = format!("content://{}/", self.copies.authority);
        let named = uris.iter().find_map(|uri| uri.strip_prefix(&ours));
        if !self.swept || named != self.landed.as_deref() {
            self.keep(named.map(str::to_owned));
        }
    }

    /// Whether [`Self::seen`] has anything to learn from a clip.
    pub(super) fn is_curious(&self) -> bool {
        !self.swept || self.landed.is_some()
    }

    /// The time of `which` came.
    pub(super) fn expired(&mut self, which: ExpiredEntry) {
        if let Some((_, name)) = self.expiring.take_if(|(entry, _)| which.names(*entry)) {
            self.copies.remove(&name);
            self.landed.take_if(|landed| *landed == name);
        }
    }

    fn keep(&mut self, kept: Option<String>) {
        self.copies.keep_only(kept.as_deref());
        self.landed = kept;
        self.swept = true;
    }
}

/// A name no other copy of this application has: 128 bits of the process's
/// random hash seed. It is no secret, since only the application the system
/// granted a URI opens one.
fn fresh_name() -> String {
    let mut name = String::with_capacity(32);
    for _ in 0..2 {
        let drawn = std::hash::RandomState::new().build_hasher().finish();
        let _ = write!(name, "{drawn:016x}");
    }
    name
}

/// `text` with every byte but the unreserved ones (RFC 3986 §2.3) as `%XX`.
fn percent_encoded(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_platform::transfer::Mime;
    use flui_platform::{ClipboardExpiry, ClipboardWrite};

    use super::*;

    fn copies(folder: PathBuf) -> Copies {
        Copies {
            folder,
            authority: "dev.app.flui.clips".to_owned(),
        }
    }

    fn media(mime: &str, bytes: &[u8]) -> Media {
        (Mime::new(mime), Arc::from(bytes))
    }

    /// A copy is one URI over a file for each of its types, named by its place and
    /// its type; the next copy leaves only its own, and none once
    /// nothing is kept.
    #[test]
    fn a_copy_is_kept_until_the_next_one() {
        let root = tempfile::tempdir().expect("a folder");
        let copies = copies(root.path().join("flui-clips"));
        copies.keep_only(None);
        let first = copies
            .store(&[
                media("image/png", b"png"),
                media("image/svg+xml", b"<svg/>"),
            ])
            .expect("the copy is written");
        let served = |copy: &Copy| {
            let folder = copies.folder.join(&copy.name);
            let mut files: Vec<(String, Vec<u8>)> = std::fs::read_dir(folder)
                .into_iter()
                .flatten()
                .map(|file| file.expect("an entry").path())
                .map(|path| {
                    let name = path.file_name().expect("a name").to_string_lossy();
                    (name.into_owned(), std::fs::read(&path).expect("its bytes"))
                })
                .collect();
            files.sort();
            files
        };
        assert_eq!(
            served(&first),
            [
                ("0000-image%2Fpng".to_owned(), b"png".to_vec()),
                ("0001-image%2Fsvg%2Bxml".to_owned(), b"<svg/>".to_vec()),
            ]
        );
        assert_eq!(first.types, ["image/png", "image/svg+xml"]);
        let uri = format!("content://dev.app.flui.clips/{}", first.name);
        assert_eq!(first.uri, uri, "one for every type");

        let second = copies.store(&[media("image/png", b"2")]).expect("written");
        assert_ne!(first.name, second.name);
        copies.keep_only(Some(&second.name));
        assert_eq!(served(&first), []);
        assert_eq!(served(&second).len(), 1);
        let refused = copies.store(&[media("image/png", b"3")]).expect("written");
        copies.remove(&refused.name);
        assert_eq!(served(&refused), []);
        assert_eq!(served(&second).len(), 1, "the clip's own copy stays");
        copies.keep_only(None);
        assert_eq!(served(&second), []);
    }

    /// The names of the copies on the disk.
    fn on_disk(served_copies: &ServedCopies) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(&served_copies.copies.folder)
            .into_iter()
            .flatten()
            .map(|copy| copy.expect("an entry").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    /// An entry no other write made.
    fn entry() -> ClipboardEntryId {
        let expiry = ClipboardExpiry::try_new(ClipboardExpiry::MIN).expect("the shortest");
        let write = ClipboardWrite::text("secret").expires_after(expiry);
        write.entry().expect("an expiring write makes one")
    }

    /// A secret's picture is off the disk at its time, also where another
    /// application's clip took its place meanwhile or the clip cannot be seen;
    /// the time of an earlier entry leaves a newer copy alone.
    #[test]
    fn a_secrets_files_go_at_its_time() {
        let root = tempfile::tempdir().expect("a folder");
        let mut served_copies = ServedCopies::new(root.path().to_owned(), "app.clips".to_owned());
        let png = [media("image/png", b"secret")];
        let (secret, other) = (entry(), entry());
        for which in [ExpiredEntry::Entry(secret), ExpiredEntry::Any] {
            let copy = served_copies.store(&png).expect("written");
            served_copies.landed(Some(copy), Some(secret));
            assert_eq!(on_disk(&served_copies).len(), 1);
            served_copies.expired(ExpiredEntry::Entry(other));
            assert_eq!(on_disk(&served_copies).len(), 1, "another entry's time");
            served_copies.expired(which);
            assert_eq!(on_disk(&served_copies), [""; 0], "{which:?}");
        }
        let copy = served_copies.store(&png).expect("written");
        served_copies.landed(Some(copy), Some(secret));
        let newer = served_copies.store(&png).expect("written");
        let name = newer.name.clone();
        served_copies.landed(Some(newer), None);
        served_copies.expired(ExpiredEntry::Any);
        assert_eq!(on_disk(&served_copies), [name]);
    }

    /// What a process that ended left is removed once a clip is seen that does
    /// not name it, the copy the clip names kept, and the application's own
    /// once another application's clip is.
    #[test]
    fn a_copy_no_clip_names_is_removed() {
        let root = tempfile::tempdir().expect("a folder");
        let fresh = || ServedCopies::new(root.path().to_owned(), "app.clips".to_owned());
        let png = [media("image/png", b"picture")];
        let earlier = fresh();
        let (clip, orphan) = (earlier.store(&png), earlier.store(&png));
        let (clip, _orphan) = (clip.expect("written"), orphan.expect("written"));
        let mut served_copies = fresh();
        assert!(served_copies.is_curious());
        let uris = ["content://other.clips/x/y".to_owned(), clip.uri.clone()];
        served_copies.seen(&uris);
        assert_eq!(on_disk(&served_copies), [clip.name]);
        assert!(served_copies.is_curious());
        served_copies.seen(&["https://flui.dev".to_owned()]);
        assert_eq!(on_disk(&served_copies), [""; 0]);
        assert!(!served_copies.is_curious());

        let _orphan = earlier.store(&png).expect("written");
        fresh().seen(&[]);
        assert_eq!(on_disk(&served_copies), [""; 0], "a clip without any URI");

        let refused = served_copies.store(&png).expect("written");
        served_copies.refused(&refused);
        assert_eq!(on_disk(&served_copies), [""; 0]);
    }

    /// A type that names no file, one that would lead out of the folder
    /// included, is left out, and the others are written.
    #[test]
    fn a_type_that_names_no_file_is_left_out() {
        let root = tempfile::tempdir().expect("a folder");
        let copies = copies(root.path().to_owned());
        let long = format!("image/{}", "x".repeat(MAX_FILE_NAME));
        let copy = copies
            .store(&[
                media(&long, b"1"),
                media("..", b"2"),
                media("../../up", b"3"),
                media("image/png", b"4"),
            ])
            .expect("the copy is written");
        assert_eq!(copy.types, ["../../up", "image/png"]);
        assert!(
            copies
                .folder
                .join(&copy.name)
                .join("0000-..%2F..%2Fup")
                .is_file(),
            "its separators are part of a name"
        );
        copies.keep_only(None);
        let none = copies.store(&[media("..", b"2")]).expect("nothing fails");
        assert_eq!(none.types, [""; 0]);
        assert!(!copies.folder.join(&none.name).exists(), "no folder for it");
    }
}
