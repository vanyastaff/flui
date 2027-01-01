//! What the runs of a project's tests would change in its references, the files they hold a result to: read,
//! shown, taken and refused (ADR-0610).
//!
//! [`Pending`] is the one reader of the store, and every way to it goes through it: the prompt and the page
//! of `flui test --review`, `flui drive references` and the MCP server's tools, whose rows [`answer`]
//! answers. None of them needs an application. A client names a change by its [`ChangeId`], and the store
//! alone says which file that is.

mod lines;
mod page;
mod pending;
mod picture;

pub use page::page;
pub use pending::{Change, Changes, Pending, Untaken, VARIABLE, lasted, store};

use flui_protocol::error::{ErrorCode, ErrorObject, Retry};
use flui_protocol::method::{
    Method, ReferencesAccept, ReferencesList, ReferencesRefuse, ReferencesShow,
};
use flui_protocol::references::{
    ChangeId, ListReferencesParams, MAX_IDS, MAX_LISTED, ReferenceChange, ReferenceChanges,
    ReferenceDone, ReferenceFailed, ReferenceHolder, ReferenceReading, ReferenceText,
    ReferencesOutcome, ReferencesParams, ShowReferenceParams,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::Interrupt;
use crate::untrusted_text::{first_of, last_of};

/// The bytes of a list for a model that are for one change, whatever a test wrote in it: a fifteenth of what
/// an answer has when its call sets no budget.
const LISTED_BYTES: usize = 1600;

/// The room for what is told of one change: bytes, as JSON writes them.
#[derive(Debug, Clone, Copy)]
struct Room {
    file: usize,
    kind: usize,
    /// Why it cannot be taken.
    trouble: usize,
    /// All of the tests that hold it.
    holders: usize,
    /// Its numbers.
    summary: usize,
}

impl Room {
    /// For a script, which is told a file by its whole name to go on with.
    const WHOLE: Self = Self {
        file: usize::MAX,
        kind: usize::MAX,
        trouble: usize::MAX,
        holders: usize::MAX,
        summary: usize::MAX,
    };

    /// Shares of `bytes`, a sixteenth of them for what is between.
    const fn of(bytes: usize) -> Self {
        Self {
            file: bytes / 4,
            kind: bytes / 16,
            trouble: bytes / 8,
            holders: bytes / 4,
            summary: bytes / 4,
        }
    }
}

/// The longest side of a picture that goes to a file, where nobody counts what it costs.
const MAX_WRITTEN_SIDE: u32 = 4096;

/// What a caller has room and time for.
pub(crate) struct Within<'a> {
    /// The largest size of its proportions that an image of a size may be sent at.
    pub(crate) image: &'a dyn Fn(u32, u32) -> (u32, u32),
    /// The bytes of a list and of a reading, without its picture; `None` for a script, which has no context to
    /// spare.
    pub(crate) text: Option<usize>,
    /// Whether nobody waits for the answer any more.
    pub(crate) is_given_up: &'a dyn Fn() -> bool,
}

impl Within<'_> {
    /// # Errors
    ///
    /// Nobody waits for the answer.
    fn ask_to_go_on(&self) -> Result<(), ErrorObject> {
        if (self.is_given_up)() {
            let why = "the call was cancelled before it came to this";
            return Err(ErrorObject::new(ErrorCode::Timeout, why).retry(Retry::Soon));
        }
        Ok(())
    }
}

/// Whether `method` is answered from the store, with no application.
#[must_use]
pub fn answers(method: &str) -> bool {
    [
        ReferencesList::NAME,
        ReferencesShow::NAME,
        ReferencesAccept::NAME,
        ReferencesRefuse::NAME,
    ]
    .contains(&method)
}

/// Answers `method`, one of those [`answers`] names, with `params` as the protocol has them. Beside the
/// answer is the PNG file it describes, where it shows a picture.
///
/// # Errors
///
/// `params` are not the method's, no change waits by that id, or the store cannot be read. A change that is
/// not taken or refused is no error of the call: the answer says so of each.
///
/// Once `interrupt` is raised a list or a reading is refused, and what takes or refuses changes ends at the one
/// it is at: the answer has what became of those before it, and says of the rest that they are as they were.
pub fn answer(
    pending: &Pending,
    method: &str,
    params: Value,
    interrupt: &Interrupt,
) -> Result<(Value, Option<Vec<u8>>), ErrorObject> {
    let image = |width: u32, height: u32| {
        let longer = width.max(height);
        if longer <= MAX_WRITTEN_SIDE {
            return (width, height);
        }
        let scaled = |side: u32| {
            let side = u64::from(side) * u64::from(MAX_WRITTEN_SIDE) / u64::from(longer);
            u32::try_from(side).unwrap_or(MAX_WRITTEN_SIDE).max(1)
        };
        (scaled(width), scaled(height))
    };
    let within = Within {
        image: &image,
        text: None,
        is_given_up: &|| interrupt.is_raised(),
    };
    answer_within(pending, method, params, &within)
}

/// [`answer`], for a caller that has so much room and time.
pub(crate) fn answer_within(
    pending: &Pending,
    method: &str,
    params: Value,
    within: &Within<'_>,
) -> Result<(Value, Option<Vec<u8>>), ErrorObject> {
    let without_a_picture = |value| (value, None);
    match method {
        ReferencesList::NAME => {
            let params: ListReferencesParams = read(method, params)?;
            list(pending, params.after, within).map(without_a_picture)
        }
        ReferencesShow::NAME => {
            let params: ShowReferenceParams = read(method, params)?;
            let (reading, png) = show(pending, params.id, within)?;
            Ok((written(&reading)?, png))
        }
        ReferencesAccept::NAME => {
            each(pending, method, params, within, Pending::take).map(without_a_picture)
        }
        ReferencesRefuse::NAME => {
            each(pending, method, params, within, Pending::refuse).map(without_a_picture)
        }
        other => Err(ErrorObject::new(
            ErrorCode::NotSupported,
            format!("`{other}` is not answered from the changes that wait"),
        )),
    }
}

fn read<T: DeserializeOwned>(method: &str, params: Value) -> Result<T, ErrorObject> {
    serde_json::from_value(params).map_err(|why| {
        let why = format!("the parameters of `{method}` were not read: {why}");
        ErrorObject::new(ErrorCode::InvalidArgument, why)
    })
}

fn written(answer: &impl Serialize) -> Result<Value, ErrorObject> {
    serde_json::to_value(answer)
        .map_err(|error| ErrorObject::new(ErrorCode::Platform, error.to_string()))
}

fn walk(pending: &Pending) -> Result<Changes, ErrorObject> {
    pending.changes().map_err(|error| {
        let why = format!("the changes that wait cannot be read: {error}");
        ErrorObject::new(ErrorCode::Platform, why)
    })
}

/// The bytes `part` takes in an answer, and those between it and the next.
fn bytes_of(part: &impl Serialize) -> Result<usize, ErrorObject> {
    Ok(written(part)?.to_string().len() + 1)
}

fn list(
    pending: &Pending,
    after: Option<ChangeId>,
    within: &Within<'_>,
) -> Result<Value, ErrorObject> {
    let found = walk(pending)?;
    // The order is that of the files, which an id says nothing of: after a change that waits no more, as one
    // that was taken since, the list is from the first again, and nothing that waits is passed over.
    let is_after = |after| {
        let last = |change: &Change| change.id() == after;
        found.waiting.iter().rposition(last).map(|at| at + 1)
    };
    let left = &found.waiting[after.and_then(is_after).unwrap_or(0)..];
    let count = |of: usize| u32::try_from(of).unwrap_or(u32::MAX);
    let mut changes = ReferenceChanges::default();
    changes.project = pending.project();
    changes.omitted = count(left.len());
    changes.elsewhere = count(found.elsewhere);
    changes.unreadable = count(found.unreadable.len());
    changes.is_cut = found.is_cut;
    // The numbers are at length in a reading, for a script as well.
    let room = Room::of(LISTED_BYTES);
    let room = match within.text {
        Some(_) => room,
        None => Room {
            summary: room.summary,
            ..Room::WHOLE
        },
    };
    let most = within.text.unwrap_or(usize::MAX);
    let mut bytes = bytes_of(&changes)?;
    for change in left.iter().take(MAX_LISTED) {
        within.ask_to_go_on()?;
        let told = told(pending, change, room);
        bytes += bytes_of(&told)?;
        if bytes > most {
            break;
        }
        changes.changes.push(told);
        changes.omitted -= 1;
    }
    written(&changes)
}

/// `change` in the words of the protocol, as much of it as there is `room` for.
fn told(pending: &Pending, change: &Change, room: Room) -> ReferenceChange {
    let mut told = ReferenceChange::new(
        change.id(),
        first_of(change.kind(), room.kind),
        file_of(pending, change, room),
        first_of(&change.summary(), room.summary),
    );
    told.is_new = !change.had_a_reference();
    let mut left = room.holders;
    for (test, age) in change.held_by() {
        let age = age.map(|age| u64::try_from(age.as_millis()).unwrap_or(u64::MAX));
        // Two at least of the longest names.
        let holder = ReferenceHolder::new(first_of(test, room.holders / 3), age);
        match bytes_of(&holder)
            .ok()
            .and_then(|bytes| left.checked_sub(bytes))
        {
            Some(rest) if told.more_holders == 0 => {
                left = rest;
                told.held_by.push(holder);
            }
            _ => told.more_holders += 1,
        }
    }
    told.trouble = (pending.trouble(change)).map(|why| first_of(&why.to_string(), room.trouble));
    told
}

/// The file of `change` from the root of the project.
fn file_of(pending: &Pending, change: &Change, room: Room) -> String {
    last_of(&pending.name_of(change.reference()), room.file)
}

fn show(
    pending: &Pending,
    id: ChangeId,
    within: &Within<'_>,
) -> Result<(ReferenceReading, Option<Vec<u8>>), ErrorObject> {
    let changes = walk(pending)?;
    let change = changes.find(id).map_err(|why| refusal(&why))?;
    within.ask_to_go_on()?;
    // The other half is for the lines, whatever a test wrote of them.
    let room = within.text.map_or(Room::WHOLE, |bytes| Room::of(bytes / 2));
    let mut reading = ReferenceReading::new(told(pending, change, room));
    let contents = match pending.contents(change) {
        Ok(contents) => contents,
        Err(why) => {
            // Another picture than the test's says nothing of the change.
            reading.not_shown = Some(first_of(&why.to_string(), room.trouble));
            return Ok((reading, None));
        }
    };
    let before = contents.before.as_deref();
    if !picture::is_one(&change.candidate()) {
        let left = match within.text {
            Some(bytes) => {
                reading.text = Some(ReferenceText::new(Vec::new(), u32::MAX));
                bytes.saturating_sub(bytes_of(&reading)?)
            }
            None => usize::MAX,
        };
        reading.text = None;
        match lines::difference(before, &contents.after, left) {
            Ok(text) => reading.text = Some(text),
            Err(why) => reading.not_shown = Some(why),
        }
        return Ok((reading, None));
    }
    let views = picture::views(before, &contents.after, within.is_given_up);
    // One that was given up in between says why of a picture that nothing is wrong with.
    within.ask_to_go_on()?;
    let views = match views {
        Ok(views) => views,
        Err(why) => {
            reading.not_shown = Some(why);
            return Ok((reading, None));
        }
    };
    let (png, picture) = (views.composed(within.image)).map_err(|error| error.to_wire())?;
    reading.picture = Some(picture);
    Ok((reading, Some(png)))
}

/// Does `what` with each change the call names, in the order it names them. Those it does not come to before the
/// call is given up are as they were, and it says so of each.
fn each(
    pending: &Pending,
    method: &str,
    params: Value,
    within: &Within<'_>,
    what: impl Fn(&Pending, &Change) -> Result<(), Untaken>,
) -> Result<Value, ErrorObject> {
    let ReferencesParams { mut ids, .. } = read(method, params)?;
    let refused = |why: String| Err(ErrorObject::new(ErrorCode::InvalidArgument, why));
    if ids.is_empty() {
        return refused(format!(
            "`{method}` names no change: `references.list` has their ids",
        ));
    }
    // A model has a line of each it named, since what was taken is taken: more than can be told are refused
    // before the first.
    let most = if within.text.is_some() {
        MAX_LISTED
    } else {
        MAX_IDS
    };
    if ids.len() > most {
        return refused(format!(
            "`{method}` names {} changes, and the most is {most}: name the rest in another call",
            ids.len()
        ));
    }
    let mut seen = std::collections::BTreeSet::new();
    ids.retain(|id| seen.insert(*id));
    let changes = walk(pending)?;
    let mut outcome = ReferencesOutcome::default();
    outcome.project = pending.project();
    let room = match within.text {
        Some(bytes) => bytes.saturating_sub(bytes_of(&outcome)?) / ids.len(),
        None => usize::MAX,
    };
    for id in ids {
        let done = within.ask_to_go_on().and_then(|()| {
            let done = changes
                .find(id)
                .and_then(|change| what(pending, change).map(|()| change));
            done.map_err(|why| refusal(&why))
        });
        match done {
            Ok(change) => {
                let mut done = ReferenceDone::new(id, String::new());
                let left = room.saturating_sub(bytes_of(&done)?);
                done.reference = last_of(&pending.name_of(change.reference()), left);
                outcome.done.push(done);
            }
            Err(mut why) => {
                let message = std::mem::take(&mut why.message);
                let mut failed = ReferenceFailed::new(id, why);
                let left = room.saturating_sub(bytes_of(&failed)?);
                failed.error.message = first_of(&message, left);
                outcome.failed.push(failed);
            }
        }
    }
    written(&outcome)
}

/// `why` as a program branches on it.
fn refusal(why: &Untaken) -> ErrorObject {
    let (code, message) = match why {
        Untaken::NotWaiting => (
            ErrorCode::NotFound,
            "no change waits by this id: a later run left another, or it was taken or refused. List them \
             again with `references.list`"
                .to_owned(),
        ),
        Untaken::Stale(_) | Untaken::Damaged => (ErrorCode::Stale, why.to_string()),
        Untaken::Outside | Untaken::UnderCi => (ErrorCode::NotSupported, why.to_string()),
        Untaken::Failed(..) => (ErrorCode::Platform, why.to_string()),
    };
    ErrorObject::new(code, message)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use serde_json::json;

    use super::*;
    use crate::testing::references::{ReferenceCase, Scene};

    /// `method` asked by one who is there for `asks` questions whether to go on, and then is not.
    fn asked_for(
        scene: &Scene,
        asks: u32,
        method: &str,
        params: Value,
    ) -> Result<Value, ErrorObject> {
        let left = Cell::new(asks);
        let within = Within {
            image: &|width, height| (width, height),
            text: None,
            is_given_up: &|| {
                let was = left.get();
                left.set(was.saturating_sub(1));
                was == 0
            },
        };
        answer_within(&scene.pending(), method, params, &within).map(|(value, _)| value)
    }

    /// What was done before the call was given up is done, and each id after it is answered so.
    #[test]
    fn a_call_that_is_given_up_ends_at_the_change_it_came_to() {
        let scene = Scene::new();
        let files = ["a.jsonl", "b.jsonl", "c.jsonl"].map(|name| scene.write(name, "old"));
        for file in &files {
            scene.differs("a", file, ReferenceCase::MOVED);
        }
        let ids: Vec<_> = scene.waiting().iter().map(Change::id).collect();
        let listed = asked_for(&scene, 2, ReferencesList::NAME, json!({})).expect_err("given up");
        assert_eq!(listed.code, ErrorCode::Timeout);
        assert!(asked_for(&scene, 3, ReferencesList::NAME, json!({})).is_ok());
        let taken = asked_for(&scene, 1, ReferencesAccept::NAME, json!({ "ids": ids }));
        let taken: ReferencesOutcome =
            serde_json::from_value(taken.expect("answered")).expect("an outcome");
        assert_eq!(taken.done.len(), 1);
        let failed: Vec<_> = (taken.failed.iter())
            .map(|failed| (failed.id, failed.error.code, failed.error.retry))
            .collect();
        let given_up = (ErrorCode::Timeout, Retry::Soon);
        assert_eq!(
            failed,
            [ids[1], ids[2]].map(|id| (id, given_up.0, given_up.1))
        );
        let texts = files.map(|file| std::fs::read_to_string(file).expect("the file"));
        assert_eq!(texts, ["new", "old", "old"]);
    }
}
