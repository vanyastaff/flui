//! The store of the references a run would change (ADR-0610): for each hold that differs, the bytes a
//! bless would write, kept until a reader takes them, refuses them, or the hold no longer differs.
//!
//! `<store>/<digest of the reference's path>/<digest of the holder>/` is the slot of one hold. In it:
//!
//! - `change`: the record, lines of `key<TAB>value` as [`record`] writes them;
//! - `candidate.<extension of the reference>`: the bytes;
//! - `difference.png`: what differs, marked, where the kind of reference has a picture of it;
//! - `summary.txt`: the numbers, in the holder's words.
//!
//! `flui_driver::references` reads this format for every front end, and a test there
//! holds the two to one.

use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::{self, ErrorKind, Read as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::testing::running;

/// The format of the record, its first line's value.
const FORMAT: &str = "1";
/// How many slots a store holds: a run that changes every reference of a large project is one to
/// bless, not to walk.
const MAX_SLOTS: usize = 1024;
/// The largest file the store keeps or a record is about: a frame of 4096 pixels a side is 64 MiB
/// before it is packed.
const MAX_FILE: usize = 128 << 20;
/// How much of a summary is kept.
const MAX_SUMMARY: usize = 64 << 10;
/// How much of a record is read back: a few paths.
const MAX_RECORD: u64 = 64 << 10;
/// How long a line of the record may be that a reader is only shown.
const MAX_SHOWN: usize = 512;

/// What a hold that differs leaves for a reader to take or refuse.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::exhaustive_structs,
    reason = "each holder states every part: a new one is a question to all of them"
)]
pub struct Candidate<'a> {
    /// What kind of reference it is, in a word shown to the reader, such as `golden`.
    pub kind: &'a str,
    /// The file the bytes would be written to.
    pub reference: &'a Path,
    /// What the hold read there; `None` where there is no file yet.
    pub before: Option<&'a [u8]>,
    /// Exactly what a bless would write.
    pub bytes: &'a [u8],
    /// A PNG that marks what differs.
    pub difference: Option<&'a [u8]>,
    /// What differs, in numbers.
    pub summary: &'a str,
    /// The other files the bytes are right beside, and what the hold read of each: a candidate of
    /// another `goldens.toml` is no candidate.
    pub depends_on: &'a [(&'a Path, &'a [u8])],
}

/// Who holds a reference: a test, by names a rebuild keeps. Two packages may each have a program and a
/// test of the same names, and hold one file.
struct Holder<'a> {
    package: Option<&'a Path>,
    test: Option<String>,
    program: String,
}

impl<'a> Holder<'a> {
    fn running(package: Option<&'a Path>) -> Self {
        let thread = std::thread::current();
        let executable = std::env::current_exe().unwrap_or_default();
        let stem = executable.file_stem().unwrap_or_default().to_string_lossy();
        Self {
            package,
            test: thread.name().and_then(running::test_on).map(str::to_owned),
            program: running::program_of(&stem).to_owned(),
        }
    }

    fn digest(&self) -> u64 {
        let package = self.package.map_or_default(Path::to_string_lossy);
        let test = self.test.as_deref().unwrap_or_default();
        fnv1a([
            package.as_bytes(),
            &[0],
            self.program.as_bytes(),
            &[0],
            test.as_bytes(),
        ])
    }

    /// Where its hold of `reference`, a whole path, waits in `store`.
    fn slot(&self, store: &Path, reference: &str) -> PathBuf {
        store
            .join(format!("{:016x}", fnv1a([reference.as_bytes()])))
            .join(format!("{:016x}", self.digest()))
    }
}

impl std::fmt::Display for Holder<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(test) = &self.test {
            write!(f, "{test} in ")?;
        }
        f.write_str(&self.program)?;
        match self.package.and_then(Path::file_name) {
            Some(package) => write!(f, " of {}", package.display()),
            None => Ok(()),
        }
    }
}

/// Has `candidate` wait in `store` in place of what the running test of `package` left for its
/// reference before.
///
/// # Errors
///
/// Why it does not wait. What the test left before is gone then too, since it is not what it draws now,
/// or the reason says that it is not.
pub(super) fn leave(
    store: &Path,
    package: Option<&Path>,
    candidate: &Candidate<'_>,
) -> Result<(), String> {
    let holder = Holder::running(package);
    let reference = location(candidate.reference)?;
    let slot = holder.slot(store, &reference.whole);
    try_leave(store, &slot, &holder, &reference, candidate).map_err(|why| match discard(&slot) {
        Ok(()) => why,
        Err(error) => format!(
            "{why}. What this test left before still waits, and is not what it draws now: refuse \
                 it, as {} cannot be removed: {error}",
            slot.display()
        ),
    })
}

fn try_leave(
    store: &Path,
    slot: &Path,
    holder: &Holder<'_>,
    reference: &FileLocation,
    candidate: &Candidate<'_>,
) -> Result<(), String> {
    let depended = candidate.depends_on.iter().map(|(_, read)| read.len());
    let sizes = [
        candidate.bytes.len(),
        candidate.before.map_or(0, <[u8]>::len),
    ];
    if sizes
        .into_iter()
        .chain(depended)
        .any(|size| size > MAX_FILE)
    {
        return Err(format!("it is larger than {} MiB", MAX_FILE >> 20));
    }
    let is_new = !slot.exists();
    if is_new && is_full(store) {
        make_room(store);
    }
    if is_new && is_full(store) {
        return Err(format!(
            "{MAX_SLOTS} changes wait already; `flui test --bless` takes all that a run finds"
        ));
    }
    let file = candidate_name(candidate.reference);
    let record = record(holder, reference, &file, candidate)?;
    let summary = kept_summary(candidate.summary);

    // Made whole beside the slot, under a name no reader takes for one.
    static STAGED: AtomicU32 = AtomicU32::new(0);
    let staged = STAGED.fetch_add(1, Ordering::Relaxed);
    let staged = slot.with_extension(format!("{}-{staged}", std::process::id()));
    let mut files: Vec<(&str, &[u8])> = vec![
        ("change", record.as_bytes()),
        (&file, candidate.bytes),
        ("summary.txt", summary.as_bytes()),
    ];
    files.extend(candidate.difference.map(|png| ("difference.png", png)));
    let kept = std::fs::create_dir_all(&staged)
        .and_then(|()| {
            (files.into_iter())
                .try_for_each(|(name, bytes)| std::fs::write(staged.join(name), bytes))
        })
        .and_then(|()| replace(&staged, slot));
    kept.map_err(|error| {
        // The first failure is the one to tell.
        let _ = std::fs::remove_dir_all(&staged);
        format!("{} cannot be written: {error}", slot.display())
    })
}

/// Renames the directory `staged` to `slot`, in place of the one there.
fn replace(staged: &Path, slot: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        discard(slot)?;
        match std::fs::rename(staged, slot) {
            // Another process of the same test left its own in between; the last one stands.
            Err(_) if tries < 3 && slot.exists() => tries += 1,
            renamed => return renamed,
        }
    }
}

/// Takes away what the running test of `package` left in `store` for `reference`.
pub(super) fn withdraw(store: &Path, package: Option<&Path>, reference: &Path) {
    let Ok(reference) = location(reference) else {
        return;
    };
    let slot = Holder::running(package).slot(store, &reference.whole);
    if let Err(error) = discard(&slot) {
        tracing::warn!(slot = %slot.display(), %error, "a change that no longer differs still waits");
    }
}

/// Takes away what waits in `slot`, and the directory of its reference once no other is in it.
///
/// # Errors
///
/// It can still be taken.
fn discard(slot: &Path) -> io::Result<()> {
    discard_by(slot, |slot| std::fs::remove_dir_all(slot))
}

/// [`discard`] by `remove`, which a program that holds a file of the slot open may stop on Windows. The
/// record goes first, so that what is left of the slot is no change.
fn discard_by(slot: &Path, remove: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
    let is_gone =
        |error: &io::Error| matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory);
    let record = slot.join("change");
    let voided = match std::fs::remove_file(&record) {
        Err(error) if !is_gone(&error) => (std::fs::OpenOptions::new().write(true))
            .truncate(true)
            .open(&record)
            .map(drop),
        _ => Ok(()),
    };
    match remove(slot) {
        Err(error) if !is_gone(&error) => {
            voided?;
            tracing::debug!(slot = %slot.display(), %error, "a slot was not removed");
        }
        _ => {
            if let Some(reference) = slot.parent() {
                // It stays where it holds another's.
                let _ = std::fs::remove_dir(reference);
            }
        }
    }
    Ok(())
}

/// The slots of `store`, the first [`MAX_SLOTS`] of them.
fn slots(store: &Path) -> impl Iterator<Item = PathBuf> {
    let directories = |of: &Path| {
        let entries = std::fs::read_dir(of).into_iter().flatten().flatten();
        entries
            .filter(|entry| entry.file_type().is_ok_and(|entry| entry.is_dir()))
            .map(|entry| entry.path())
    };
    directories(store)
        .take(MAX_SLOTS)
        .flat_map(move |reference| directories(&reference))
        .take(MAX_SLOTS)
}

/// Whether `store` holds [`MAX_SLOTS`]. Two processes that ask at once may each add one.
fn is_full(store: &Path) -> bool {
    slots(store).count() >= MAX_SLOTS
}

/// Makes room in `store`, which is full, by what was left for files whose directory is gone, as tests over
/// temporary directories leave. However new it is: what would not wait instead is a change of a file that is
/// there.
fn make_room(store: &Path) {
    let is_lost = |slot: &PathBuf| {
        let mut record = String::new();
        // What a hold is making is its own.
        slot.extension().is_none()
            && std::fs::File::open(slot.join("change"))
                .and_then(|file| file.take(MAX_RECORD).read_to_string(&mut record))
                .is_ok()
            && (record.lines())
                .find_map(|line| line.strip_prefix("within\t"))
                .is_some_and(|within| matches!(Path::new(within).try_exists(), Ok(false)))
    };
    // Found first: Windows removes no directory that is being read.
    let mut lost = Vec::new();
    lost.extend(slots(store).filter(is_lost));
    for slot in lost {
        if let Err(error) = discard(&slot) {
            tracing::debug!(slot = %slot.display(), %error, "a slot was not removed");
        }
    }
}

/// Where a file is, which may not be there yet, nor its directory.
struct FileLocation {
    /// The one path of it: that of the nearest directory there is, links followed, and the rest.
    whole: String,
    /// That directory.
    within: String,
}

fn location(path: &Path) -> Result<FileLocation, String> {
    let shown = path.display();
    let path = std::path::absolute(path).map_err(|error| format!("{shown}: {error}"))?;
    for there in path.ancestors() {
        let canonical = match std::fs::canonicalize(there) {
            Ok(canonical) => canonical,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(format!("{shown} cannot be found: {error}")),
        };
        let rest = path.strip_prefix(there).unwrap_or(Path::new(""));
        let is_plain = |part| matches!(part, Component::Normal(_));
        let (whole, within) = if rest.as_os_str().is_empty() {
            let within = canonical.parent().unwrap_or(&canonical).to_owned();
            (canonical, within)
        } else {
            (canonical.join(rest), canonical)
        };
        return match (whole.to_str(), within.to_str()) {
            (Some(whole), Some(within))
                if rest.components().all(is_plain) && !whole.contains(char::is_control) =>
            {
                Ok(FileLocation {
                    whole: whole.to_owned(),
                    within: within.to_owned(),
                })
            }
            _ => Err(format!("{shown:?} is no path a record can hold")),
        };
    }
    Err(format!("{shown} is in no directory there is"))
}

/// What the record of `candidate`, which `holder` leaves, says, with its bytes in `file`.
fn record(
    holder: &Holder<'_>,
    reference: &FileLocation,
    file: &str,
    candidate: &Candidate<'_>,
) -> Result<String, String> {
    let before = candidate.before.map_or_else(|| "none".to_owned(), stamp);
    let FileLocation { whole, within } = reference;
    let mut record = format!(
        "format\t{FORMAT}\nid\t{:016x}\nkind\t{}\nheld_by\t{}\nreference\t{whole}\nwithin\t{within}\n\
         before\t{before}\ncandidate\t{}\t{file}\n",
        id(whole, candidate.before, candidate.bytes),
        shown(candidate.kind),
        shown(&holder.to_string()),
        stamp(candidate.bytes),
    );
    for (path, read) in candidate.depends_on {
        // Text writes are infallible.
        let _ = writeln!(
            record,
            "depends_on\t{}\t{}",
            stamp(read),
            location(path)?.whole
        );
    }
    Ok(record)
}

/// What names a change: its reference, what that was, and what it would be. The numbers a reader saw
/// are of this change alone.
fn id(reference: &str, before: Option<&[u8]>, bytes: &[u8]) -> u64 {
    let length = before.map(|before| (before.len() as u64).to_le_bytes());
    fnv1a([
        reference.as_bytes(),
        &[0, u8::from(before.is_some())],
        length.as_ref().map_or(&[][..], |length| &length[..]),
        before.unwrap_or_default(),
        bytes,
    ])
}

/// The length and digest of `bytes`.
fn stamp(bytes: &[u8]) -> String {
    format!("{} {:016x}", bytes.len(), fnv1a([bytes]))
}

/// FNV-1a over `parts` as one: it tells a changed file from an unchanged one, not a forged one.
fn fnv1a<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> u64 {
    let bytes = parts.into_iter().flatten();
    bytes.fold(0xcbf2_9ce4_8422_2325, |digest, &byte| {
        (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The name of the candidate's file, with the extension of `reference` so that a viewer opens it.
fn candidate_name(reference: &Path) -> String {
    let extension = reference.extension().and_then(OsStr::to_str);
    let is_plain = |extension: &&str| {
        (1..=16).contains(&extension.len()) && extension.bytes().all(|b| b.is_ascii_alphanumeric())
    };
    match extension.filter(is_plain) {
        Some(extension) => format!("candidate.{extension}"),
        None => "candidate".to_owned(),
    }
}

/// `text` as one line of at most [`MAX_SHOWN`] bytes.
fn shown(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    line[..line.floor_char_boundary(MAX_SHOWN)].to_owned()
}

/// `summary`, whole up to [`MAX_SUMMARY`], and past it with a last line that says it is cut.
fn kept_summary(summary: &str) -> String {
    if summary.len() <= MAX_SUMMARY {
        return summary.to_owned();
    }
    let kept = &summary[..summary.floor_char_boundary(MAX_SUMMARY)];
    format!("{kept}\n(cut here: {} bytes in all)", summary.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What another program holds open on Windows stays, and is a change no longer; only where not even
    /// the record can be voided does the holder hear that it can still be taken.
    #[test]
    #[cfg_attr(miri, ignore = "it writes files, which the isolation of miri refuses")]
    fn a_slot_that_cannot_be_removed_is_a_change_no_longer() {
        let store = std::env::temp_dir().join(format!("flui-voided-{}", std::process::id()));
        let slot = store.join("of/one");
        std::fs::create_dir_all(&slot).expect("a slot");
        std::fs::write(slot.join("change"), "format\t1\n").expect("a record");
        std::fs::write(slot.join("candidate.png"), "drawn").expect("a candidate");
        let in_use = |_: &Path| Err(io::Error::from(ErrorKind::PermissionDenied));
        discard_by(&slot, in_use).expect("it is void");
        assert!(slot.join("candidate.png").exists());
        assert!(!slot.join("change").exists());

        // What is no file is neither removed as one nor emptied.
        std::fs::create_dir(slot.join("change")).expect("a directory");
        let left = discard_by(&slot, in_use).expect_err("it stands");
        assert!(left.kind() != ErrorKind::PermissionDenied, "{left}");
        discard(&slot).expect("removed");
        assert_eq!(std::fs::read_dir(&store).expect("the store").count(), 0);
        std::fs::remove_dir(&store).expect("it is empty");
    }
}
