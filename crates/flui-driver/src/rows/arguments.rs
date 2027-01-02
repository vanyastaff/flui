//! What a caller of a front end wrote, and the run of the app it is meant for (ADR-0502).
//!
//! An app numbers its windows and elements from the start in every run, so `e12` read from one
//! names something else in the next. A front end writes the run behind each handle it shows
//! ([`QualifiedHandle`]), and takes it off again here: a call is made in the run its handles are
//! of, or nowhere.

use flui_protocol::error::{ErrorCode, ErrorObject, HandleKind};
use flui_protocol::method::Change;
use flui_protocol::session::{QualifiedHandle, RunMark};
use flui_protocol::tree::line_of_run;
use serde_json::Value;

use super::Row;
use crate::call_repeats;
use crate::trace::{WireSchema, kind_of};

/// The field of an answer that quotes an element's line, whose handle the schema does not tell from
/// the text beside it.
pub(crate) const COVERED_BY: &str = "covered_by";

/// The parameter that names an entry of a window's journal, a place in one run of the app, which counts
/// its entries anew. A point of a window is the other place that does not say its run.
pub(crate) const SINCE: &str = "since";

/// The window read where a call leaves its window out, for the questions whose answer does not
/// depend on which it is.
const ANY_WINDOW: &str = "w1";

/// The arguments of a call, read as its method's parameters. They are given out for the run of the
/// app that their handles are of, and for no other.
#[derive(Debug, Clone, PartialEq)]
pub struct Arguments {
    /// As the app reads them.
    params: Value,
    /// `None` when they name no handle, so any run may answer.
    target_run: Option<TargetRun>,
    change: Change,
    repeats: bool,
}

/// The run a call is meant for, by a handle it names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct TargetRun {
    run: RunMark,
    /// The handle, as the caller wrote it.
    handle: String,
    kind: HandleKind,
}

impl Arguments {
    /// The parameters to send to `run`, the run of the app that answers; `None` where that is no
    /// app but its supervisor.
    ///
    /// # Errors
    ///
    /// `stale`, with a handle that is of another run.
    pub fn for_run(&self, run: Option<RunMark>) -> Result<Value, ErrorObject> {
        match &self.target_run {
            Some(target_run) if Some(target_run.run) != run => Err(target_run.refusal()),
            _ => Ok(self.params.clone()),
        }
    }

    /// What the call does to the hold its row names, when the caller's lease holds nothing
    /// (ADR-0421 §3).
    #[must_use]
    pub const fn change(&self) -> Change {
        self.change
    }

    /// Whether the call may be sent again when its answer did not arrive.
    #[must_use]
    pub const fn repeats(&self) -> bool {
        self.repeats
    }
}

impl TargetRun {
    /// The refusal to make the call in another run. It does not name that run: a reader would write
    /// it behind the handle it has.
    fn refusal(&self) -> ErrorObject {
        let look = match self.kind {
            HandleKind::Window => "list the windows",
            HandleKind::TrailEntry => "read the trail",
            HandleKind::Dialog => "read the dialog",
            HandleKind::InspectNode => "inspect the tree",
            _ => "read the window",
        };
        let why = format!(
            "`{}` is of a run of the app that is not the one that answers now, where that name may \
             be something else's: nothing was sent; {look} again",
            self.handle
        );
        ErrorObject::new(ErrorCode::Stale, why).handle(self.kind, self.handle.clone())
    }
}

impl Row {
    /// Reads `params` as a caller wrote them, each handle with the mark of its run behind it, and
    /// checks them against the method's own. A window may be left out, which
    /// [`name_window`](Self::name_window) fills in, but not beside a place in one run that no handle
    /// says the run of: an entry of a journal, a point.
    ///
    /// # Errors
    ///
    /// Why `params` are not the method's, or name no one run: a handle with no mark, handles of two
    /// runs, or a place of a run they do not name.
    pub fn read(&self, mut params: Value) -> Result<Arguments, String> {
        let mut target_run: Option<TargetRun> = None;
        for place in WireSchema::of_the_protocol().handles(self.name, false, &params) {
            let Some(Value::String(place)) = params.pointer_mut(&place) else {
                continue;
            };
            let handle = place.clone();
            let unmarked = QualifiedHandle::unmarked(&handle);
            // What is no handle stays as it was written, for the method's own parameters to refuse.
            let Some(kind) = kind_of(unmarked) else {
                continue;
            };
            let read =
                QualifiedHandle::read(&handle).map_err(|why| format!("`{handle}`: {why}"))?;
            read.handle.clone_into(place);
            let run = read.run;
            match &target_run {
                Some(target_run) if target_run.run != run => {
                    return Err(format!(
                        "`{}` and `{handle}` are of two runs of the app: read the window again, \
                         and name both as it does",
                        target_run.handle
                    ));
                }
                Some(_) => {}
                None => target_run = Some(TargetRun { run, handle, kind }),
            }
        }
        if target_run.is_none()
            && let Some(place) = self.place_of_a_run(&params)
        {
            return Err(format!(
                "{place} is a place in one run of the app, and nothing here says which: name its \
                 `window` too"
            ));
        }
        let mut named = params.clone();
        self.name_window(&mut named, Some(ANY_WINDOW));
        let (change, as_read) = self.change(&named)?;
        // Read, an object may be a list of its fields, whose places the schema does not have.
        let schema = WireSchema::of_the_protocol();
        let places = |params: &Value| {
            let handles = schema.handles(self.name, false, params).len();
            handles + schema.points(self.name, params).len()
        };
        if places(&as_read) > places(&named) {
            return Err(
                "a handle or a point stands where none is looked for: write each object with the \
                 names of its fields"
                    .to_owned(),
            );
        }
        let repeats = call_repeats(self.name, &named);
        Ok(Arguments {
            params,
            target_run,
            change,
            repeats,
        })
    }

    /// Writes `run` behind each handle in `answer`, the method's as the app gave it, the one in the
    /// line of the element that covers another included. The supervisor, which is no `run`, names
    /// none.
    pub fn qualify(&self, answer: &mut Value, run: Option<RunMark>) {
        let Some(run) = run else { return };
        for place in WireSchema::of_the_protocol().handles(self.name, true, answer) {
            if let Some(Value::String(handle)) = answer.pointer_mut(&place) {
                *handle = QualifiedHandle::new(&*handle, run).to_string();
            }
        }
        if let Some(Value::String(line)) = answer.get_mut(COVERED_BY)
            && let Some(of_run) = line_of_run(line, run)
        {
            *line = of_run;
        }
    }

    /// The first of `params` that names a place in one run of the app and does not say which.
    fn place_of_a_run(&self, params: &Value) -> Option<&'static str> {
        let is_given = |value: Option<&Value>| value.is_some_and(|value| !value.is_null());
        if is_given(params.get(SINCE)) && self.counts_since() {
            return Some("`since`");
        }
        let points = WireSchema::of_the_protocol().points(self.name, params);
        (!points.is_empty()).then_some("a point")
    }
}

/// Writes `run` behind each handle that `refusal` names, as the app gave it: its subject's, and
/// those of the elements it lists. What its message says stays the app's.
pub fn qualify_refusal(refusal: &mut ErrorObject, run: RunMark) {
    if let Some(
        HandleKind::Window
        | HandleKind::Element
        | HandleKind::TrailEntry
        | HandleKind::InspectNode
        | HandleKind::Dialog,
    ) = refusal.kind
        && let Some(handle) = &mut refusal.handle
    {
        *handle = QualifiedHandle::new(&*handle, run).to_string();
    }
    // Taken apart once: two fields are lent out together.
    let refusal = &mut **refusal;
    let lines = refusal.candidates.iter_mut().chain(&mut refusal.covered_by);
    for line in lines {
        if let Some(of_run) = line_of_run(line, run) {
            *line = of_run;
        }
    }
}
