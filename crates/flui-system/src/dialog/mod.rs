//! The system's modal dialogs: open and save dialogs, and the message box.
//!
//! A widget acquires [`FileDialogs`] through
//! `ctx.capability::<FileDialogCapability>()`, or [`MessageBoxes`] through
//! `ctx.capability::<MessageBoxCapability>()`, in a lifecycle hook of a
//! widget in a window. Each handle is bound to that window: its dialogs are
//! modal to it, the window holds at most one dialog at a time, whichever
//! handle asked for it, and a dialog ends with the window.
//!
//! A dialog lasts while someone waits for its answer. [`FileDialogs::open`],
//! [`FileDialogs::save`] and [`MessageBoxes::show`] hand out a [`Dialog`];
//! dropping it, or the window closing, dismisses the system's dialog through
//! the [`DialogHold`] its backend gave for it, and frees the window for the
//! next one.

#[cfg(any(test, target_arch = "wasm32", target_os = "android", target_os = "ios"))]
pub(crate) mod handed_over;
mod message;
mod question;
mod request;
mod table;
#[cfg(not(target_arch = "wasm32"))]
mod write;

#[cfg(target_arch = "wasm32")]
use std::path::PathBuf;
use std::sync::Arc;
use std::{any::Any, cell::Cell, fmt, future::Future, rc::Rc, rc::Weak};

#[cfg(target_arch = "wasm32")]
use flui_platform::capability::CompletionSource;
use flui_platform::capability::{
    AbandonedReason, Capability, Completion, ProviderContext, Resolver, WindowRef,
};
use flui_platform::{SystemFailure, Unsupported, UnsupportedReason};

#[cfg(any(not(target_arch = "wasm32"), test))]
use crate::off_owner::NotRun;
use crate::off_owner::OffOwner;
pub use message::{
    MessageAnswer, MessageBoxBackend, MessageBoxCapability, MessageBoxRequest, MessageBoxResult,
    MessageBoxes, MessageButtons, MessageLevel,
};
pub use request::{
    FileFilter, FolderFile, FolderPath, MAX_TEXT_LEN, MalformedRequest, OpenRequest, PickedFile,
    PickedForm, Picks, SaveLocation, SaveRequest,
};
use table::{Asking, DialogScope, Ending, OpenDialog, OpenDialogs};
#[cfg(not(target_arch = "wasm32"))]
use write::write_file;
// The web provider lists a folder before it reads a byte, by the type a
// folder pick is made of.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use request::FolderListing;
// What a provider that names a save's file itself, or hands over a pick's
// contents, decides the same way on the web, on iOS and on Android.
#[cfg(any(target_arch = "wasm32", target_os = "ios", test))]
pub(crate) use handed_over::{admit_read, save_file_name};

/// The file dialog capability: `ctx.capability::<FileDialogCapability>()`
/// hands out [`FileDialogs`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum FileDialogCapability {}

impl Capability for FileDialogCapability {
    type Handle = FileDialogs;
    const NAME: &'static str = "file-dialog";
}

/// Why a dialog gave no answer. The user cancelling a file dialog is not an
/// error: it answers `Ok(None)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum DialogError {
    /// The window already shows a dialog; ask again once it answers.
    #[error("the window already shows a dialog")]
    Busy,
    /// The request is malformed, as the [`MalformedRequest`] says. Nothing
    /// was shown.
    #[error("the dialog request is malformed: {0}")]
    InvalidRequest(#[from] MalformedRequest),
    /// The service the backend shows dialogs through is not here (no file
    /// chooser portal), or cannot show this request (a MIME type filter
    /// where the system's dialog filters by name only); the [`Unsupported`]
    /// says why and whether trying later may help.
    #[error("the dialog service cannot do this: {0}")]
    Unsupported(#[from] Unsupported),
    /// The window the dialog was modal to closed: before it answered, or
    /// before it was asked for, in which case nothing was shown.
    #[error("the window closed before the dialog answered")]
    WindowClosed,
    /// The system answered with a pick that is not a local file, which this
    /// handle cannot hand out.
    #[error("the pick is not a local file")]
    NotAFile,
    /// A pick matches none of the request's filters: its system's dialog
    /// let the user past them (a browser's file input offers every file
    /// beside them, a desktop dialog takes a typed name). The whole answer
    /// is refused, since it is not what the request asked the user for;
    /// nothing was read. [`FileDialogs::open`] says what is checked where.
    #[error("a pick matches none of the request's filters")]
    NotInFilter,
    /// The picks hold more than the request's
    /// [`max_bytes`](OpenRequest::max_bytes), on a system that hands over a
    /// pick's contents (a browser, iOS), which read nothing past the check;
    /// the handle holds every backend's answer to the same bound.
    #[error("the picks hold {actual} bytes, more than the {limit} the request reads")]
    TooLarge {
        /// The picks' size, as the system declared it or as far as it was
        /// read.
        actual: u64,
        /// The request's [`max_bytes`](OpenRequest::max_bytes).
        limit: u64,
    },
    /// The system failed in a way the handle does not name; the
    /// [`SystemFailure`] says where the failure came from, for diagnostics.
    #[error("the system failed: {0}")]
    Failed(#[from] SystemFailure),
    /// A picked folder holds more than the request's
    /// [`max_entries`](OpenRequest::max_entries), on a system that hands
    /// over a folder's files (a browser). A backend that walks the folder
    /// stops at the bound, so how many it holds is not known, and reads
    /// nothing.
    #[error("the folder holds more than the {limit} entries the request takes")]
    TooManyEntries {
        /// The request's [`max_entries`](OpenRequest::max_entries).
        limit: usize,
    },
}

impl DialogError {
    /// What is not here, when that is why the dialog failed.
    #[must_use]
    pub const fn unsupported(&self) -> Option<Unsupported> {
        match self {
            Self::Unsupported(unsupported) => Some(*unsupported),
            Self::Busy
            | Self::InvalidRequest(_)
            | Self::WindowClosed
            | Self::NotAFile
            | Self::NotInFilter
            | Self::TooLarge { .. }
            | Self::Failed(_)
            | Self::TooManyEntries { .. } => None,
        }
    }
}

/// What a dialog answers a piece of its work that no thread took: a save's
/// write, an Android picker's read.
#[cfg(any(not(target_arch = "wasm32"), test))]
pub(crate) fn off_owner_refusal<T>(reason: NotRun) -> Result<T, DialogError> {
    Err(match reason {
        NotRun::Busy => DialogError::Unsupported(Unsupported::of::<FileDialogCapability>(
            UnsupportedReason::Unavailable,
        )),
        NotRun::NoThread(code) => {
            DialogError::Failed(code.map_or(SystemFailure::MalformedAnswer, SystemFailure::Os))
        }
    })
}

/// What an open dialog answers: what the user picked, `None` when the user
/// cancelled. The picks hold one file unless the request
/// [allowed several](OpenRequest::allow_multiple).
pub type OpenResult = Result<Option<Picks>, DialogError>;

/// What a save dialog answers: where the user chose to save, `None` when the
/// user cancelled.
pub type SaveResult = Result<Option<SaveLocation>, DialogError>;

/// What a backend gives the handle for each dialog it shows: the system's
/// dialog stays up while the handle holds it.
///
/// The handle drops it when the dialog ends, whatever ended it: the answer,
/// the caller dropping its [`Dialog`], the window closing, the UI runtime
/// retiring. A backend whose system dialog is still up when its hold drops
/// dismisses it there (the portal's `Request.Close`, the ticket of a started
/// activity, the close a Windows dialog's thread is asked for), and one that
/// has answered does nothing. The handle drops it on the owner thread, with
/// none of its own state borrowed.
#[must_use = "dropping the hold dismisses the dialog it holds"]
pub struct DialogHold {
    #[expect(dead_code, reason = "held for its drop")]
    keep: Box<dyn Any>,
    /// Whether only the person answers the dialog from now on.
    persons: Rc<Cell<bool>>,
}

impl DialogHold {
    /// A hold whose drop drops `keep`: the value whose `Drop` dismisses the
    /// system's dialog. `()` holds nothing, for a backend that answered already.
    /// One whose dialog cannot be dismissed returns [`standing`](Self::standing).
    pub fn new(keep: impl Any) -> Self {
        Self {
            keep: Box::new(keep),
            persons: Rc::default(),
        }
    }

    /// A hold of a dialog that stays on screen after it, holding `keep`: a page cannot close
    /// the browser's file picker. Only the person answers such a dialog: a development client
    /// that answered in their place would leave it over the window (ADR-0558 §1).
    pub fn standing(keep: impl Any) -> Self {
        Self {
            keep: Box::new(keep),
            persons: Rc::new(Cell::new(true)),
        }
    }

    /// The same hold, of a dialog the person answers alone once `answered` is set: they have
    /// answered it, and what they chose is being done (Android writes a save to the place
    /// they picked). An answer a development client gave then would be a second one.
    pub fn answered_once(mut self, answered: Rc<Cell<bool>>) -> Self {
        self.persons = answered;
        self
    }

    /// Set while only the person answers the dialog.
    pub(crate) fn persons(&self) -> Rc<Cell<bool>> {
        Rc::clone(&self.persons)
    }
}

impl fmt::Debug for DialogHold {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DialogHold").finish_non_exhaustive()
    }
}

/// The system's file dialogs as [`FileDialogs`] reach them.
///
/// Owner-local. A backend answers each dialog through its [`Resolver`] when
/// the user does; it never calls back into the handle. A request it
/// receives is well formed, its window is open and shows no other dialog of
/// the handle's. Each call returns the [`DialogHold`] the dialog lasts by.
pub trait FileDialogBackend: 'static {
    /// Show an open dialog modal to `window`.
    fn open(
        &self,
        window: &WindowRef,
        request: OpenRequest,
        answer: Resolver<OpenResult>,
    ) -> DialogHold;

    /// Show a save dialog modal to `window`.
    fn save(
        &self,
        window: &WindowRef,
        request: SaveRequest,
        answer: Resolver<SaveResult>,
    ) -> DialogHold;

    /// Whether the system shows a dialog only while it handles a gesture of the person, as a
    /// browser does. A question kept from such a system for a development client is not shown
    /// once the client goes: it ends as unavailable.
    fn needs_gesture(&self) -> bool {
        false
    }
}

/// What an open dialog's answer is held to, whichever backend gave it: kept
/// from the request, which the backend takes.
struct OpenAnswerRule {
    multiple: bool,
    folders: bool,
    filters: Vec<FileFilter>,
    max_entries: usize,
    max_bytes: u64,
}

impl OpenAnswerRule {
    fn of(request: &OpenRequest) -> Self {
        Self {
            multiple: request.is_multiple(),
            folders: request.picks_folders(),
            filters: request.filters.clone(),
            max_entries: request.max_entries,
            max_bytes: request.max_bytes,
        }
    }

    /// Admit `picks` as an answer of the request, or the first thing that
    /// keeps them from being one: more picks than it allowed or a pick of a
    /// form it does not ask for ([`SystemFailure::MalformedAnswer`]), a
    /// handed-over folder past [`max_entries`](OpenRequest::max_entries), a
    /// name none of its filters means, handed-over contents past
    /// [`max_bytes`](OpenRequest::max_bytes) together.
    fn admit(&self, picks: &Picks) -> Result<(), DialogError> {
        if !self.multiple && picks.len() > 1 {
            return Err(SystemFailure::MalformedAnswer.into());
        }
        let held = |contents: &[u8]| u64::try_from(contents.len()).unwrap_or(u64::MAX);
        let mut handed_over: u64 = 0;
        for picked in picks {
            match picked.form() {
                // Whether a path names a file or a folder is the file
                // system's to say.
                PickedForm::Path(_) => {}
                PickedForm::Contents { contents, .. } if !self.folders => {
                    handed_over = handed_over.saturating_add(held(contents));
                }
                PickedForm::Folder { files, .. } if self.folders => {
                    if files.len() > self.max_entries {
                        return Err(DialogError::TooManyEntries {
                            limit: self.max_entries,
                        });
                    }
                    for file in files {
                        handed_over = handed_over.saturating_add(held(file.contents()));
                    }
                }
                PickedForm::Contents { .. }
                | PickedForm::Folder { .. }
                | PickedForm::Download { .. } => {
                    return Err(SystemFailure::MalformedAnswer.into());
                }
            }
        }
        if !request::names_admit(&self.filters, picks) {
            return Err(DialogError::NotInFilter);
        }
        if handed_over > self.max_bytes {
            return Err(DialogError::TooLarge {
                actual: handed_over,
                limit: self.max_bytes,
            });
        }
        Ok(())
    }
}

/// Widget-facing file dialogs for one window.
///
/// Owner-thread (`!Send`), cheap to clone. A dialog answers through its
/// [`Dialog`], which settles at an owner turn after the user answers, never
/// inside the call that asked.
#[derive(Clone)]
pub struct FileDialogs {
    backend: Rc<dyn FileDialogBackend>,
    scope: DialogScope,
    /// The runtime's places for a save's write.
    off_owner: Rc<OffOwner>,
}

impl FileDialogs {
    /// A handle over `backend` for the acquisition `ctx`, bound to the
    /// acquiring widget's window.
    ///
    /// # Errors
    ///
    /// [`Unsupported`] with [`UnsupportedReason::NoWindow`] when the widget
    /// is in no window: a dialog is modal to one.
    pub fn try_new(
        backend: impl FileDialogBackend,
        ctx: &ProviderContext<'_>,
    ) -> Result<Self, Unsupported> {
        Ok(Self {
            backend: Rc::new(backend),
            scope: DialogScope::try_new::<FileDialogCapability>(ctx)?,
            off_owner: OffOwner::of(ctx),
        })
    }

    /// Show an open dialog.
    ///
    /// A backend that answers several picks to a request that allowed one,
    /// or a pick of a form the request cannot have (a handed-over folder to
    /// a file dialog, a handed-over file to a folder dialog, a download),
    /// answers [`SystemFailure::MalformedAnswer`]: its answer is not one the
    /// request can have. A pick at a path is taken either way: whether it
    /// names a file or a folder is the file system's to say.
    ///
    /// Every pick is held to the request's filters by its name, on every
    /// host: a system's dialog may let the user past them (a name typed
    /// into it, a link whose target has another name, a type that only
    /// conforms to an allowed one). When the filters name extensions and
    /// file names only and no filter names a pick ([`FileFilter::matches`]),
    /// the whole answer is [`DialogError::NotInFilter`], and no pick is
    /// handed out. A request that offers a filter of
    /// [every file](FileFilter::all_files) admits every pick. A request with
    /// a MIME type among its filters is not checked here: a file's type is
    /// its system's to tell, so the backend that mapped the pattern judges
    /// the pick by it.
    ///
    /// What a system hands over rather than names by a path is held to the
    /// request's bounds, on every host: a handed-over folder of more files
    /// than [`max_entries`](OpenRequest::max_entries) is
    /// [`DialogError::TooManyEntries`], and handed-over files, a folder's
    /// among them, that hold more than
    /// [`max_bytes`](OpenRequest::max_bytes) together are
    /// [`DialogError::TooLarge`].
    pub fn open(&self, request: OpenRequest) -> Dialog<OpenResult> {
        let asked = request.check().map(|()| question::open(&request));
        let rule = Rc::new(OpenAnswerRule::of(&request));
        let read = Rc::clone(&rule);
        let backend = Rc::clone(&self.backend);
        self.scope.show(Asking {
            asked,
            needs_gesture: self.backend.needs_gesture(),
            ask: Box::new(move |window, answer| backend.open(window, request, answer)),
            check: Box::new(move |result| match result {
                Ok(Some(picks)) => rule.admit(&picks).map(|()| Some(picks)),
                result => result,
            }),
            read: Box::new(move |reply| question::read_open(&read, reply)),
        })
    }

    /// Show a save dialog.
    ///
    /// A backend that names a selected filter the request does not have, or
    /// answers a folder, answers [`SystemFailure::MalformedAnswer`].
    ///
    /// A request that carries [`contents`](SaveRequest::contents) answers
    /// once they are written: a backend that hands over no path (a browser,
    /// iOS's document picker)
    /// writes them itself and answers the file it wrote; to a path the user
    /// chose, the handle writes them on a thread of its own, since no file
    /// system call runs on the owner thread (ADR-0360 §2), and a failed
    /// write answers [`DialogError::Failed`] with the system's code. The
    /// contents replace the chosen file whole or not at all, through a new
    /// file beside it that takes its name: a chosen link is written through
    /// to the file it leads to, and the replaced file's mode is kept. Where
    /// no new file can be made beside the chosen one (a sandbox's document
    /// folder, a read-only folder) the contents are written into the file
    /// itself, and a write that fails midway there leaves it cut short. The
    /// window is free for the next dialog once the user has chosen; the
    /// write itself cannot be called back, so dropping the [`Dialog`] while
    /// it runs drops only the answer.
    pub fn save(&self, request: SaveRequest) -> Dialog<SaveResult> {
        let asked = request.check().map(|()| question::save(&request));
        let filters = request.filters.len();
        let contents = request.contents.clone();
        let written = contents.clone();
        let backend = Rc::clone(&self.backend);
        let chosen = self.scope.show(Asking {
            asked,
            needs_gesture: self.backend.needs_gesture(),
            ask: Box::new(move |window, answer| backend.save(window, request, answer)),
            check: Box::new(move |result| match result {
                Ok(Some(location))
                    if location.filter().is_some_and(|index| index >= filters)
                        || matches!(location.file().form(), PickedForm::Folder { .. }) =>
                {
                    Err(SystemFailure::MalformedAnswer.into())
                }
                result => result,
            }),
            read: Box::new(move |reply| question::read_save(filters, written.as_ref(), reply)),
        });
        match contents {
            Some(contents) => self.write_where_chosen(chosen, contents),
            None => chosen,
        }
    }

    /// `chosen`'s answer, after `contents` are written to the path it chose;
    /// a location without a path was written by the backend.
    fn write_where_chosen(
        &self,
        chosen: Dialog<SaveResult>,
        contents: Arc<[u8]>,
    ) -> Dialog<SaveResult> {
        let Dialog {
            completion: chosen,
            guard,
        } = chosen;
        let completions = self.scope.completions.clone();
        let off_owner = Rc::clone(&self.off_owner);
        let (completion, caller) = completions.pending();
        let mut waiting = Some((caller, contents));
        chosen.on_complete(move |outcome| {
            let Some((caller, contents)) = waiting.take() else {
                return;
            };
            match outcome {
                Ok(Ok(Some(location))) => match location.file().path() {
                    Some(path) => {
                        write_file(
                            &off_owner,
                            &completions,
                            path.to_path_buf(),
                            contents,
                            location,
                            caller,
                        );
                    }
                    // The backend wrote the contents itself (a browser, iOS).
                    None => {
                        // A retired owner has nobody left to answer.
                        let _ = caller.resolve(Ok(Some(location)));
                    }
                },
                Ok(unwritten) => {
                    // A retired owner has nobody left to answer.
                    let _ = caller.resolve(unwritten);
                }
                // The backend dropped its answer: so does the handle.
                Err(_) => drop(caller),
            }
        });
        Dialog { completion, guard }
    }
}

/// A save to a path on a system with no file system of its own: a backend
/// of this platform hands over no path, so only a stand-in answers one.
#[cfg(target_arch = "wasm32")]
fn write_file(
    _: &OffOwner,
    _: &CompletionSource,
    _: PathBuf,
    _: Arc<[u8]>,
    _: SaveLocation,
    caller: Resolver<SaveResult>,
) {
    // A retired owner has nobody left to answer.
    let _ = caller.resolve(Err(DialogError::Unsupported(Unsupported::of::<
        FileDialogCapability,
    >(
        UnsupportedReason::NotOnThisPlatform,
    ))));
}

impl fmt::Debug for FileDialogs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileDialogs")
            .field("window", &self.scope.window.id())
            .finish_non_exhaustive()
    }
}

/// Dismisses its dialog when dropped, unless the dialog ended first.
#[derive(Default)]
struct DialogGuard {
    open: Weak<OpenDialogs>,
    open_dialog: Weak<OpenDialog>,
}

impl Drop for DialogGuard {
    fn drop(&mut self) {
        if let (Some(open), Some(open_dialog)) = (self.open.upgrade(), self.open_dialog.upgrade()) {
            open.end(&open_dialog, Ending::Dismissed);
        }
    }
}

/// A dialog the system shows, and the answer it will give.
///
/// Owner-thread (`!Send`). The dialog lasts while this value, or the closure
/// or future it was turned into, is held: dropping it dismisses the system's
/// dialog and frees the window for the next one, and nothing is delivered.
/// The answer settles at an owner turn, never inside the call that asked;
/// when the window closes first it is [`DialogError::WindowClosed`], and when
/// the UI runtime retires first the completion ends
/// [`OwnerRetired`](AbandonedReason::OwnerRetired).
#[must_use = "dropping a dialog dismisses it"]
pub struct Dialog<T: 'static> {
    completion: Completion<T>,
    guard: DialogGuard,
}

impl<T: 'static> Dialog<T> {
    /// Runs `f` once, with the outcome, at an owner turn boundary; the
    /// dialog stays up until then.
    ///
    /// `f` is an `FnMut` called at most once, as
    /// [`Completion::on_complete`] says; the dialog is dismissed if `f` is
    /// dropped unrun.
    pub fn on_complete(self, mut f: impl FnMut(Result<T, AbandonedReason>) + 'static) {
        let Self { completion, guard } = self;
        completion.on_complete(move |outcome| {
            // Held until the outcome arrives, so the dialog stays up.
            let _guard = &guard;
            f(outcome);
        });
    }

    /// Takes the outcome if it has settled: `None` while the dialog is up,
    /// and after the outcome was taken.
    pub fn poll(&mut self) -> Option<Result<T, AbandonedReason>> {
        self.completion.poll()
    }

    /// The outcome as a future, for code outside the frame path; dropping
    /// the future dismisses the dialog.
    pub fn into_future(self) -> impl Future<Output = Result<T, AbandonedReason>> {
        let Self { completion, guard } = self;
        let outcome = completion.into_future();
        async move {
            let _guard = guard;
            outcome.await
        }
    }
}

impl<T: 'static> fmt::Debug for Dialog<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dialog")
            .field("completion", &self.completion)
            .finish_non_exhaustive()
    }
}
