//! The store of the references a run would change, and what becomes of each (ADR-0610).
//!
//! `flui_foundation::testing::references` writes the store and says what is in it; the test
//! `what_a_hold_leaves_is_read_whole` holds the two sides to one format. A record names files,
//! and whatever a test program did is in it: it is sized before it is read, its paths are written to
//! only inside the workspace, and what it says is compared with the files themselves first.

use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::{self, ErrorKind, Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use flui_foundation::durable::{sync_file, sync_folder};
use flui_protocol::references::ChangeId;
use tempfile::NamedTempFile;

/// The variable that names the store to the tests of a run.
pub const VARIABLE: &str = "FLUI_PENDING_REFERENCES";
/// The store of a project, in cargo's directory.
const STORE: &str = "flui-pending";

/// The format of a record this reader knows.
const FORMAT: &str = "1";
/// The largest file a record is about, as the writer has it.
const MAX_FILE: u64 = 128 << 20;
/// The largest record: a few paths.
const MAX_RECORD: u64 = 64 << 10;
/// The largest summary, with the writer's line that says it is cut.
const MAX_SUMMARY: u64 = (64 << 10) + 128;
/// How many entries of one directory are looked at. The writer stops at a quarter of it.
const MAX_ENTRIES: usize = 4096;
/// How many files a candidate may depend on.
const MAX_DEPENDS: usize = 16;
/// How long what may still be wanted stays, though its directory is gone or its hold did not finish.
const KEPT_AT_LEAST: Duration = Duration::from_hours(24);

/// What waits for the files of one workspace.
#[derive(Debug)]
pub struct Pending {
    store: PathBuf,
    /// Cargo's directory where it is one in the workspace, canonical.
    built_into: Option<PathBuf>,
    /// The workspace, canonical: nothing outside it is written.
    root: PathBuf,
    /// Whether `CI` is set: nothing is taken or refused there, whoever asks.
    is_under_ci: bool,
}

/// What a walk of the store found.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Changes {
    /// In the order of their references.
    pub waiting: Vec<Change>,
    /// How many wait for files outside the workspace, or in cargo's directory.
    pub elsewhere: usize,
    /// The slots that read as nothing, with why.
    pub unreadable: Vec<(PathBuf, String)>,
    /// The store holds more than was looked at.
    pub is_cut: bool,
}

/// One change of one reference, which one or more tests left.
#[derive(Debug)]
pub struct Change {
    record: Record,
    /// Never empty.
    pending_places: Vec<PendingPlace>,
}

/// The two contents of a reference that a change is between.
#[derive(Debug)]
pub(super) struct Contents {
    /// What the reference is; `None` where there is no file yet.
    pub(super) before: Option<Vec<u8>>,
    /// What it would be.
    pub(super) after: Vec<u8>,
}

/// Where a change waits, and what holds it there.
#[derive(Debug)]
struct PendingPlace {
    slot: PathBuf,
    /// The test, in the writer's words.
    by: String,
}

/// The length and digest of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Stamp {
    length: u64,
    digest: u64,
}

/// What the file `change` of a slot says.
#[derive(Debug)]
struct Record {
    id: u64,
    kind: String,
    held_by: String,
    reference: PathBuf,
    /// The nearest directory of the reference that there was when the test held it.
    within: PathBuf,
    before: Option<Stamp>,
    candidate: Stamp,
    /// The candidate's name in its slot.
    file: String,
    depends_on: Vec<(Stamp, PathBuf)>,
}

/// Why a change is not taken, and nothing is written. A file of the workspace is named from its root.
#[derive(Debug)]
#[non_exhaustive]
pub enum Untaken {
    /// A later run, or another reader, took its place.
    NotWaiting,
    /// This file is not as it was when the test held the change to it.
    Stale(PathBuf),
    /// The candidate is not the bytes the test left.
    Damaged,
    /// The reference is not a file of the workspace.
    Outside,
    /// The variable `CI` is set, to whatever value.
    UnderCi,
    /// The file could not be read or written.
    Failed(PathBuf, io::Error),
}

/// A step of a take, ahead of which another program may have changed what was compared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    MakeDirectory,
    Stage,
    Rename,
}

impl fmt::Display for Untaken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotWaiting => f.write_str("a later run left something else: review again"),
            Self::Stale(file) => write!(
                f,
                "{} changed since the test ran: run the test again",
                file.display()
            ),
            Self::Damaged => {
                f.write_str("the candidate is not what the test left: run the test again")
            }
            Self::Outside => f.write_str("its reference is no file of this workspace"),
            Self::UnderCi => {
                f.write_str("nothing is taken or refused under CI (the variable `CI` is set)")
            }
            Self::Failed(file, error) => write!(f, "{}: {error}", file.display()),
        }
    }
}

/// The store of the project that builds into `target`.
#[must_use]
pub fn store(target: &Path) -> PathBuf {
    target.join(STORE)
}

impl Pending {
    /// What waits in the store of `target` for the workspace at `root`.
    ///
    /// # Errors
    ///
    /// `root` cannot be found.
    pub fn try_of(target: &Path, root: &Path) -> io::Result<Self> {
        let root = std::fs::canonicalize(root)?;
        // A workspace may itself be in a directory cargo builds into, or be one.
        let built_into = std::fs::canonicalize(target)
            .ok()
            .filter(|target| target.starts_with(&root) && *target != root);
        Ok(Self {
            store: store(target),
            built_into,
            root,
            is_under_ci: std::env::var_os("CI").is_some(),
        })
    }

    /// What waits, read from the records alone.
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    pub fn changes(&self) -> io::Result<Changes> {
        let (slots, is_cut) = self.slots()?;
        let mut changes = Changes {
            is_cut,
            ..Changes::default()
        };
        let mut by_reference: BTreeMap<_, Change> = BTreeMap::new();
        for slot in slots.into_iter().filter(|slot| is_named_by_a_digest(slot)) {
            match Record::read(&slot) {
                Ok(record) => {
                    let key = (
                        record.reference.clone(),
                        record.id,
                        record.before,
                        record.candidate,
                    );
                    let by = record.held_by.clone();
                    let change = by_reference.entry(key).or_insert_with(|| Change {
                        record,
                        pending_places: Vec::new(),
                    });
                    change.pending_places.push(PendingPlace { slot, by });
                }
                // One that was taken away, or that a run takes away now, is none.
                Err(_) if !slot.exists() || is_void(&slot) => {}
                Err(why) => changes.unreadable.push((slot, why)),
            }
        }
        for change in by_reference.into_values() {
            if self.holds(&change.record.reference) {
                changes.waiting.push(change);
            } else {
                changes.elsewhere += 1;
            }
        }
        Ok(changes)
    }

    /// Clears what no one can take or wants: a slot whose change was taken away while its files stayed, and,
    /// a day after it was left, a change of a file outside the workspace whose directory is gone, as a test
    /// over a temporary directory leaves, or what a hold was making and never finished. The day is for a
    /// workspace that is unmounted or switched away. A change of this workspace is never dropped, whatever a
    /// run did or did not hold: only a person knows that its test is gone.
    ///
    /// # Errors
    ///
    /// The store cannot be read.
    pub fn clear(&self) -> io::Result<()> {
        let is_old = |path: &Path| age_of(path).is_some_and(|age| age > KEPT_AT_LEAST);
        for slot in self.slots()?.0 {
            let is_lost = if is_named_by_a_digest(&slot) {
                if is_void(&slot) {
                    remove_void(&slot, || {});
                    continue;
                }
                is_old(&slot.join("change"))
                    && Record::read(&slot).is_ok_and(|record| {
                        !self.holds(&record.reference)
                            && matches!(record.within.try_exists(), Ok(false))
                    })
            } else {
                is_old(&slot)
            };
            if is_lost {
                discard(&slot);
            }
        }
        Ok(())
    }

    /// Whether `file`, by its one path, is of the workspace: what cargo's directory in it holds is not, since
    /// a test makes its scratch files there.
    fn holds(&self, file: &Path) -> bool {
        file.starts_with(&self.root)
            && (self.built_into.as_deref()).is_none_or(|directory| !file.starts_with(directory))
    }

    /// Why `change` cannot be taken as things are, but for `CI`.
    #[must_use]
    pub fn trouble(&self, change: &Change) -> Option<Untaken> {
        self.contents(change).err()
    }

    /// What the reference of `change` is and what it would be, both as the test had them.
    ///
    /// # Errors
    ///
    /// It cannot be taken as things are.
    pub(super) fn contents(&self, change: &Change) -> Result<Contents, Untaken> {
        self.checked(change).map_err(|why| self.named(why))
    }

    /// Writes the bytes of `change` over its reference, as a bless would, and drops it, with what other
    /// tests left that would write the same.
    ///
    /// # Errors
    ///
    /// Nothing is written and the change waits on.
    pub fn take(&self, change: &Change) -> Result<(), Untaken> {
        self.take_by(change, |_| {}).map_err(|why| self.named(why))
    }

    /// [`Self::take`], which calls `before` ahead of each step: what another program may do in between.
    fn take_by(&self, change: &Change, mut before: impl FnMut(Step)) -> Result<(), Untaken> {
        self.ask_is_allowed()?;
        let bytes = self.checked(change)?.after;
        let reference = &change.record.reference;
        let failed = |error| Untaken::Failed(reference.clone(), error);
        let directory = reference.parent().ok_or(Untaken::Outside)?;
        before(Step::MakeDirectory);
        if !self.is_a_file_of_the_workspace(reference) {
            return Err(Untaken::Outside);
        }
        std::fs::create_dir_all(directory).map_err(failed)?;
        before(Step::Stage);
        // It may have been made by another in between, as a link.
        if std::fs::canonicalize(directory).map_err(failed)? != directory {
            return Err(Untaken::Outside);
        }
        let staged = stage(directory, &bytes).map_err(failed)?;
        before(Step::Rename);
        self.checked(change)?;
        put(staged, reference, change.had_a_reference())?;
        sync_folder(directory);
        change.drop_all_alike();
        Ok(())
    }

    /// Drops `change`. The reference stays as it is.
    ///
    /// # Errors
    ///
    /// It waits no more, or its record cannot be removed.
    pub fn refuse(&self, change: &Change) -> Result<(), Untaken> {
        self.ask_is_allowed()?;
        let slots = change
            .pending_places
            .iter()
            .map(|pending_place| &pending_place.slot);
        let waiting: Vec<_> = slots.filter(|slot| change.is_in(slot)).collect();
        if waiting.is_empty() {
            return Err(Untaken::NotWaiting);
        }
        for slot in waiting {
            let failed = |error| self.named(Untaken::Failed(slot.clone(), error));
            try_discard(slot).map_err(failed)?;
        }
        Ok(())
    }

    /// Whoever asks, a run on a build machine leaves the files and the store as they are: what it would
    /// take, nobody would see.
    const fn ask_is_allowed(&self) -> Result<(), Untaken> {
        if self.is_under_ci {
            return Err(Untaken::UnderCi);
        }
        Ok(())
    }

    /// `why` with its file named from the workspace.
    fn named(&self, why: Untaken) -> Untaken {
        let named = |file: PathBuf| PathBuf::from(self.name_of(&file));
        match why {
            Untaken::Stale(file) => Untaken::Stale(named(file)),
            Untaken::Failed(file, error) => Untaken::Failed(named(file), error),
            Untaken::NotWaiting | Untaken::Damaged | Untaken::Outside | Untaken::UnderCi => why,
        }
    }

    /// `file` from the root of the workspace, with `/` between its parts; whole where it is not of it.
    #[must_use]
    pub fn name_of(&self, file: &Path) -> String {
        let Ok(file) = file.strip_prefix(&self.root) else {
            return file.display().to_string();
        };
        let parts: Vec<_> = file.iter().map(|part| part.to_string_lossy()).collect();
        parts.join("/")
    }

    /// The name of the workspace's directory.
    pub(super) fn directory_name(&self) -> String {
        let name = self.root.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// The root of the workspace, as a person writes it.
    pub(super) fn project(&self) -> String {
        let root = self.root.to_string_lossy();
        // Windows puts this before a canonical path, which names a drive the same without it.
        match root.strip_prefix(r"\\?\") {
            Some(rest) if cfg!(windows) && rest.as_bytes().get(1) == Some(&b':') => rest.to_owned(),
            _ => root.into_owned(),
        }
    }

    /// The directory of the store.
    #[must_use]
    pub fn directory(&self) -> &Path {
        &self.store
    }

    /// The same, as on a machine where `CI` is set, or is not.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn as_if_under_ci(self, is_under_ci: bool) -> Self {
        Self {
            is_under_ci,
            ..self
        }
    }

    /// Both contents, once everything the hold read is still as it read it.
    fn checked(&self, change: &Change) -> Result<Contents, Untaken> {
        let record = &change.record;
        let slots = change
            .pending_places
            .iter()
            .map(|pending_place| &pending_place.slot);
        let slot = slots
            .into_iter()
            .find(|slot| change.is_in(slot))
            .ok_or(Untaken::NotWaiting)?;
        if !self.is_a_file_of_the_workspace(&record.reference) {
            return Err(Untaken::Outside);
        }
        let candidate = record.candidate.read(&slot.join(&record.file))?;
        let candidate = candidate.ok_or(Untaken::Damaged)?;
        let stale = || Untaken::Stale(record.reference.clone());
        let before = match record.before {
            Some(before) => Some(before.read(&record.reference)?.ok_or_else(stale)?),
            // Whatever is there now, even a link to nothing, was not when the test looked.
            None if std::fs::symlink_metadata(&record.reference).is_ok() => return Err(stale()),
            None => None,
        };
        for (stamp, file) in &record.depends_on {
            stamp
                .read(file)?
                .ok_or_else(|| Untaken::Stale(file.clone()))?;
        }
        if id(&record.reference, before.as_deref(), &candidate) != record.id {
            return Err(Untaken::Damaged);
        }
        Ok(Contents {
            before,
            after: candidate,
        })
    }

    /// Whether `reference` is where it says, links followed, and that is inside the workspace.
    fn is_a_file_of_the_workspace(&self, reference: &Path) -> bool {
        // Of a file that is not there yet the nearest directory that is.
        let there = reference.ancestors().find_map(|there| {
            let canonical = std::fs::canonicalize(there).ok()?;
            Some(canonical == there)
        });
        there == Some(true) && *reference != self.root && self.holds(reference)
    }

    /// The directories in the store that a hold made whole or was making, and whether there is more
    /// than was looked at. What has another name, or is a link, is none of the store's.
    fn slots(&self) -> io::Result<(Vec<PathBuf>, bool)> {
        let (mut references, mut is_cut) = entries(&self.store)?;
        references.retain(|reference| is_named_by_a_digest(reference) && is_a_directory(reference));
        let mut slots = Vec::new();
        for reference in references {
            if slots.len() >= MAX_ENTRIES {
                is_cut = true;
                break;
            }
            // A run may just have taken it away.
            if let Ok((of_it, is_more)) = entries(&reference) {
                slots.extend(of_it);
                is_cut |= is_more;
            }
        }
        // One being made has more after its digest.
        slots.retain(|slot| is_named_by_a_digest(&slot.with_extension("")) && is_a_directory(slot));
        slots.sort_unstable();
        Ok((slots, is_cut))
    }
}

impl Changes {
    /// The change that waits as `id`.
    ///
    /// # Errors
    ///
    /// None does, or two say they do, of which a record no hold wrote is one.
    pub(super) fn find(&self, id: ChangeId) -> Result<&Change, Untaken> {
        let mut named = self.waiting.iter().filter(|change| change.id() == id);
        match (named.next(), named.next()) {
            (Some(change), None) => Ok(change),
            (None, _) => Err(Untaken::NotWaiting),
            (Some(_), Some(_)) => Err(Untaken::Damaged),
        }
    }
}

impl Change {
    /// What names it to a program.
    #[must_use]
    pub const fn id(&self) -> ChangeId {
        ChangeId::new(self.record.id)
    }

    /// What kind of reference it is, in the word of the hold: `golden`, `layout`, `capture`.
    #[must_use]
    pub fn kind(&self) -> &str {
        &self.record.kind
    }

    /// The file it is of.
    #[must_use]
    pub fn reference(&self) -> &Path {
        &self.record.reference
    }

    /// Whether the reference was there when the test held it.
    #[must_use]
    pub fn had_a_reference(&self) -> bool {
        self.record.before.is_some()
    }

    /// The tests that left it, each with how long ago where that can be told.
    pub fn held_by(&self) -> impl Iterator<Item = (&str, Option<Duration>)> {
        (self.pending_places.iter()).map(|pending_place| {
            (
                &*pending_place.by,
                age_of(&pending_place.slot.join("change")),
            )
        })
    }

    /// The file of what the reference would be.
    #[must_use]
    pub fn candidate(&self) -> PathBuf {
        self.pending_places[0].slot.join(&self.record.file)
    }

    /// The picture that marks what differs, where there is one.
    #[must_use]
    pub fn difference(&self) -> Option<PathBuf> {
        let picture = self.pending_places[0].slot.join("difference.png");
        picture.is_file().then_some(picture)
    }

    /// The numbers, in the words of the hold, or that they cannot be read.
    #[must_use]
    pub fn summary(&self) -> String {
        let file = self.pending_places[0].slot.join("summary.txt");
        read_whole(&file, MAX_SUMMARY).map_or_else(
            |error| format!("(the numbers cannot be read: {error})"),
            |summary| String::from_utf8_lossy(&summary).into_owned(),
        )
    }

    /// Whether it is what `slot` holds now.
    fn is_in(&self, slot: &Path) -> bool {
        Record::read(slot).is_ok_and(|record| {
            record.id == self.record.id
                && record.reference == self.record.reference
                && record.candidate == self.record.candidate
        })
    }

    /// Drops every slot of its reference that would write the same bytes.
    fn drop_all_alike(&self) {
        let directory = self.pending_places[0].slot.parent();
        let slots = directory.and_then(|directory| entries(directory).ok());
        for slot in slots.map_or_default(|(slots, _)| slots) {
            let is_alike = Record::read(&slot).is_ok_and(|record| {
                record.reference == self.record.reference
                    && record.candidate == self.record.candidate
            });
            if is_alike {
                discard(&slot);
            }
        }
    }
}

impl Record {
    fn read(slot: &Path) -> Result<Self, String> {
        let bytes =
            read_whole(&slot.join("change"), MAX_RECORD).map_err(|error| error.to_string())?;
        let text = String::from_utf8(bytes).map_err(|_| "its record is no text".to_owned())?;
        Self::parse(&text)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().map(|line| line.split_once('\t'));
        match lines.next().flatten() {
            Some(("format", FORMAT)) => {}
            Some(("format", other)) => {
                return Err(format!("it is of format {other:?}, of another `flui`"));
            }
            _ => return Err("its record names no format".to_owned()),
        }
        let mut one: BTreeMap<&str, &str> = BTreeMap::new();
        let mut depends_on = Vec::new();
        for line in lines {
            let (key, value) = line.ok_or("a line of its record is no key and value")?;
            if key == "depends_on" {
                let (stamp, path) = value.split_once('\t').ok_or("it depends on no path")?;
                depends_on.push((Stamp::parse(stamp)?, whole_path(path)?));
            } else if one.insert(key, value).is_some() {
                return Err(format!("its record names {key:?} twice"));
            }
        }
        if depends_on.len() > MAX_DEPENDS {
            return Err(format!("it depends on more than {MAX_DEPENDS} files"));
        }
        let mut value = |key: &str| {
            one.remove(key)
                .ok_or_else(|| format!("its record has no {key:?}"))
        };
        let (candidate, file) = value("candidate")?
            .split_once('\t')
            .ok_or("its record names no candidate")?;
        let before = value("before")?;
        let record = Self {
            id: digest_of(value("id")?)?,
            kind: value("kind")?.to_owned(),
            held_by: value("held_by")?.to_owned(),
            reference: whole_path(value("reference")?)?,
            within: whole_path(value("within")?)?,
            before: (before != "none")
                .then(|| Stamp::parse(before))
                .transpose()?,
            candidate: Stamp::parse(candidate)?,
            file: candidate_file(file)?.to_owned(),
            depends_on,
        };
        if !record.reference.starts_with(&record.within) {
            return Err("its reference is not in the directory it names".to_owned());
        }
        match one.into_keys().next() {
            Some(key) => Err(format!(
                "its record names {key:?}, which this `flui` has not"
            )),
            None => Ok(record),
        }
    }
}

impl Stamp {
    fn parse(text: &str) -> Result<Self, String> {
        let not_one = || format!("{text:?} is no length and digest");
        let (length, digest) = text.split_once(' ').ok_or_else(not_one)?;
        let length = length.parse().map_err(|_| not_one())?;
        if length > MAX_FILE {
            return Err(format!(
                "it is of a file larger than {} MiB",
                MAX_FILE >> 20
            ));
        }
        Ok(Self {
            length,
            digest: digest_of(digest)?,
        })
    }

    /// The bytes of the file at `path` where they are those it is of; `None` where they are others, or
    /// there is no such file.
    fn read(self, path: &Path) -> Result<Option<Vec<u8>>, Untaken> {
        match read_whole(path, self.length) {
            Ok(bytes) => {
                let is_it = bytes.len() as u64 == self.length && fnv1a([&bytes[..]]) == self.digest;
                Ok(is_it.then_some(bytes))
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::NotFound | ErrorKind::FileTooLarge | ErrorKind::InvalidInput
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(Untaken::Failed(path.to_owned(), error)),
        }
    }
}

/// `5 minutes`, in the largest unit there is one of.
#[must_use]
pub fn lasted(age: Duration) -> String {
    let secs = age.as_secs();
    let units = [(24 * 60 * 60, "day"), (60 * 60, "hour"), (60, "minute")];
    match units.into_iter().find(|(unit, _)| secs >= *unit) {
        None => "less than a minute".to_owned(),
        Some((unit, name)) => match secs / unit {
            1 => format!("1 {name}"),
            many => format!("{many} {name}s"),
        },
    }
}

/// The digest `text` spells in sixteen hexadecimal digits.
fn digest_of(text: &str) -> Result<u64, String> {
    Some(text)
        .filter(|text| is_a_digest(text))
        .and_then(|text| u64::from_str_radix(text, 16).ok())
        .ok_or_else(|| format!("{text:?} is no digest"))
}

fn is_a_digest(text: &str) -> bool {
    text.len() == 16 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Whether `slot` is one a hold made whole, and not one it was making.
fn is_named_by_a_digest(slot: &Path) -> bool {
    slot.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_a_digest)
}

fn is_a_directory(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|there| there.is_dir())
}

/// `text` as a path from the root with no step back in it.
fn whole_path(text: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(text);
    let is_plain = |part: Component<'_>| match part {
        // On Windows a colon in a name writes to a stream beside the file.
        Component::Normal(name) => !cfg!(windows) || !name.as_encoded_bytes().contains(&b':'),
        Component::Prefix(_) | Component::RootDir => true,
        Component::CurDir | Component::ParentDir => false,
    };
    let is_whole =
        path.is_absolute() && path.components().all(is_plain) && !text.contains(char::is_control);
    is_whole
        .then_some(path)
        .ok_or_else(|| format!("{text:?} is no whole path"))
}

/// `name` where it is one the writer gives a candidate.
fn candidate_file(name: &str) -> Result<&str, String> {
    let is_one = match name.strip_prefix("candidate") {
        Some("") => true,
        Some(rest) => rest.strip_prefix('.').is_some_and(|extension| {
            !extension.is_empty() && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
        }),
        None => false,
    };
    is_one
        .then_some(name)
        .ok_or_else(|| format!("{name:?} is no candidate's name"))
}

/// What names a change: its reference, what that was, and what it would be.
fn id(reference: &Path, before: Option<&[u8]>, bytes: &[u8]) -> u64 {
    let length = before.map(|before| (before.len() as u64).to_le_bytes());
    fnv1a([
        reference.to_string_lossy().as_bytes(),
        &[0, u8::from(before.is_some())],
        length.as_ref().map_or(&[][..], |length| &length[..]),
        before.unwrap_or_default(),
        bytes,
    ])
}

/// FNV-1a over `parts` as one.
fn fnv1a<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> u64 {
    let bytes = parts.into_iter().flatten();
    bytes.fold(0xcbf2_9ce4_8422_2325, |digest, &byte| {
        (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The bytes of the file at `path`, of which there are at most `at_most`. What is no plain file is not
/// opened: a pipe would hold the reader for good.
fn read_whole(path: &Path, at_most: u64) -> io::Result<Vec<u8>> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "it is no plain file",
        ));
    }
    let file = File::open(path)?;
    let too_large = || {
        let why = format!("it is larger than {at_most} bytes");
        io::Error::new(ErrorKind::FileTooLarge, why)
    };
    if file.metadata()?.len() > at_most {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    // It may grow while it is read.
    file.take(at_most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > at_most {
        return Err(too_large());
    }
    Ok(bytes)
}

/// The entries of `directory` up to [`MAX_ENTRIES`], and whether it has more; none where it is missing.
fn entries(directory: &Path) -> io::Result<(Vec<PathBuf>, bool)> {
    let mut read = match std::fs::read_dir(directory) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Vec::new(), false)),
        read => read?,
    };
    let entries = read
        .by_ref()
        .take(MAX_ENTRIES)
        .map(|entry| Ok(entry?.path()))
        .collect::<io::Result<Vec<_>>>()?;
    Ok((entries, read.next().is_some()))
}

/// `bytes` in a file of `directory` under a name of its own.
fn stage(directory: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(".flui-review-");
    // As any file a program makes there, not for its owner alone.
    #[cfg(unix)]
    builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let mut staged = builder.tempfile_in(directory)?;
    staged.write_all(bytes)?;
    sync_file(staged.as_file())?;
    Ok(staged)
}

/// Renames `staged` to `reference`: over the file there where it `replaces` one, and otherwise over
/// none, whoever wrote one since.
fn put(staged: NamedTempFile, reference: &Path, replaces: bool) -> Result<(), Untaken> {
    let done = if replaces {
        staged.persist(reference)
    } else {
        staged.persist_noclobber(reference)
    };
    match done {
        Ok(_) => Ok(()),
        Err(error) if !replaces && error.error.kind() == ErrorKind::AlreadyExists => {
            Err(Untaken::Stale(reference.to_owned()))
        }
        // Windows refuses to replace a file another program holds open.
        Err(error) => Err(Untaken::Failed(reference.to_owned(), error.error)),
    }
}

/// Whether the change of `slot` was taken away and its files stayed, held open by another program on
/// Windows: a slot is made with its record, so one that has none, or an empty one, is that.
fn is_void(slot: &Path) -> bool {
    match std::fs::symlink_metadata(slot.join("change")) {
        Ok(record) => record.is_file() && record.len() == 0,
        Err(error) => error.kind() == ErrorKind::NotFound && is_a_directory(slot),
    }
}

/// Removes `slot`, which [`is_void`], calling `before` ahead of the rename that sets it aside. A hold may
/// leave a change in its place meanwhile, which then goes back.
fn remove_void(slot: &Path, before: impl FnOnce()) {
    before();
    let aside = slot.with_extension(format!("{}-void", std::process::id()));
    if std::fs::rename(slot, &aside).is_err() {
        // Still held open: it is no change, and the next run tries again.
        return;
    }
    if is_void(&aside) {
        discard(&aside);
    } else if let Err(error) = std::fs::rename(&aside, slot) {
        // A later hold has left its own there, and that one stands.
        tracing::debug!(slot = %slot.display(), %error, "a slot was replaced");
    }
}

/// How long ago what is at `path` was written; `None` where that cannot be told.
fn age_of(path: &Path) -> Option<Duration> {
    let written = std::fs::symlink_metadata(path).ok()?.modified().ok()?;
    // A clock set back since makes it new.
    Some(written.elapsed().unwrap_or_default())
}

/// Takes away what waits in `slot`, and the directory of its reference once no other is in it. The
/// record goes first: a file of the slot that another program holds open stays on Windows, and what is
/// left is no change.
///
/// # Errors
///
/// It can still be taken.
fn try_discard(slot: &Path) -> io::Result<()> {
    match std::fs::remove_file(slot.join("change")) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    match std::fs::remove_dir_all(slot) {
        Err(error) if error.kind() != ErrorKind::NotFound => {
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

/// [`try_discard`], for a slot whose stay costs no more than a line of the next review.
fn discard(slot: &Path) {
    if let Err(error) = try_discard(slot) {
        tracing::debug!(slot = %slot.display(), %error, "a change still waits");
    }
}

#[cfg(test)]
mod tests;
