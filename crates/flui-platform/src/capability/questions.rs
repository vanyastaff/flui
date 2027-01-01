//! What a window asks a person, and who answers it beside the system (ADR-0558).
//!
//! A capability that shows a system's dialog keeps the questions it asks, and lets a UI runtime reach
//! them through [`Questions`], a slot of the runtime's [`RuntimeLocals`](super::RuntimeLocals): the
//! capability as [`Asks`], the runtime as [`Client`]. A runtime without a client changes nothing: the
//! system is asked, and only the system answers.
//!
//! The types here are plain data in the words the system would show. They name no type of the
//! development agent, which reads them into its own.

use std::cell::RefCell;
use std::fmt;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::sync::Arc;

use super::Resolver;
use crate::WindowId;

/// The number of one question, never given to another of its UI runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct QuestionNumber(NonZeroU32);

impl QuestionNumber {
    /// The question numbered `number`.
    #[must_use]
    pub const fn new(number: NonZeroU32) -> Self {
        Self(number)
    }

    /// The number.
    #[must_use]
    pub const fn get(self) -> NonZeroU32 {
        self.0
    }
}

/// What a window asks a person.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Question {
    /// Which files or folders to open.
    Open(OpenQuestion),
    /// Where to save.
    Save(SaveQuestion),
    /// Which button of a message to press.
    Message(MessageQuestion),
}

/// Which files or folders to open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OpenQuestion {
    /// The dialog's title.
    pub title: Option<String>,
    /// The folder it opens in.
    pub directory: Option<PathBuf>,
    /// The accepting button's label.
    pub accept_label: Option<String>,
    /// The filters offered, the selected one first; none for folders.
    pub filters: Vec<FilterOffered>,
    /// Whether folders are asked for, not files.
    pub folders: bool,
    /// Whether several may be picked.
    pub multiple: bool,
    /// The most bytes the picks may hold together where their contents are handed over.
    pub max_bytes: u64,
    /// The most files a folder may hold where its files are handed over.
    pub max_entries: usize,
}

/// Where to save.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveQuestion {
    /// The dialog's title.
    pub title: Option<String>,
    /// The folder it opens in.
    pub directory: Option<PathBuf>,
    /// The file name it proposes.
    pub suggested_name: Option<String>,
    /// The accepting button's label.
    pub accept_label: Option<String>,
    /// The filters offered, the selected one first.
    pub filters: Vec<FilterOffered>,
    /// How many bytes the save writes; `None` when the application writes the file itself, to a path.
    pub contents_len: Option<usize>,
}

/// A filter of a file dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FilterOffered {
    /// Its name.
    pub name: String,
    /// The extensions it admits, without the dot.
    pub extensions: Vec<String>,
    /// The file names it admits.
    pub file_names: Vec<String>,
    /// The MIME types it admits.
    pub mime_types: Vec<String>,
    /// Whether it admits every file.
    pub all_files: bool,
}

/// Which button of a message to press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageQuestion {
    /// The box's title.
    pub title: Option<String>,
    /// The message.
    pub message: String,
    /// More about it.
    pub detail: Option<String>,
    /// How serious it is.
    pub level: MessageSeverity,
    /// The buttons, in the order a box reads them, each with the label the request gave it.
    pub buttons: Vec<(MessageButton, Option<String>)>,
    /// The button Return presses.
    pub default: MessageButton,
}

/// How serious a message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MessageSeverity {
    /// Something to know.
    Info,
    /// Something that may go wrong.
    Warning,
    /// Something that went wrong.
    Error,
}

/// A button of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum MessageButton {
    /// Accepts.
    Ok,
    /// Cancels.
    Cancel,
    /// Yes.
    Yes,
    /// No.
    No,
}

/// A client's answer to a [`Question`].
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reply {
    /// The question is left, as a person closes the dialog.
    Cancelled,
    /// Opens these files, handed over as a browser does.
    Files(Vec<FileGiven>),
    /// Opens this folder, handed over as a browser does.
    Folder {
        /// The folder's name.
        name: String,
        /// The files in it, each named by its path from the folder, with `/`.
        files: Vec<FileGiven>,
    },
    /// Opens these files or folders of the machine the application runs on.
    Paths(Vec<PathBuf>),
    /// Takes what is saved under this name, writing nothing.
    SaveAs {
        /// The file's name.
        name: String,
        /// Which of the question's filters is selected.
        filter: Option<usize>,
    },
    /// Saves to this path of the machine the application runs on.
    SaveTo {
        /// The file.
        path: PathBuf,
        /// Which of the question's filters is selected.
        filter: Option<usize>,
    },
    /// Presses this button.
    Button(MessageButton),
}

impl fmt::Debug for Reply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => f.write_str("Cancelled"),
            Self::Files(files) => f.debug_tuple("Files").field(files).finish(),
            Self::Folder { name, files } => f
                .debug_struct("Folder")
                .field("name", name)
                .field("files", files)
                .finish(),
            Self::Paths(paths) => f.debug_tuple("Paths").field(paths).finish(),
            Self::SaveAs { name, filter } => f
                .debug_struct("SaveAs")
                .field("name", name)
                .field("filter", filter)
                .finish(),
            Self::SaveTo { path, filter } => f
                .debug_struct("SaveTo")
                .field("path", path)
                .field("filter", filter)
                .finish(),
            Self::Button(button) => f.debug_tuple("Button").field(button).finish(),
        }
    }
}

/// A file a client hands over.
#[derive(Clone, PartialEq, Eq)]
pub struct FileGiven {
    /// Its name.
    pub name: String,
    /// What it holds.
    pub contents: Arc<[u8]>,
}

impl fmt::Debug for FileGiven {
    /// The contents by their length: they are the user's.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileGiven")
            .field("name", &self.name)
            .field("contents_len", &self.contents.len())
            .finish()
    }
}

/// What a reply that was taken came to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReplyOutcome {
    /// What a save answered by [`Reply::SaveAs`] would have written.
    pub saved: Option<SavedContents>,
}

impl ReplyOutcome {
    /// A save taken under a name, of `contents`.
    #[must_use]
    pub const fn saving(contents: SavedContents) -> Self {
        Self {
            saved: Some(contents),
        }
    }
}

/// The contents of a save nothing was written of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SavedContents {
    /// How many bytes they are.
    pub bytes: u64,
    /// Their SHA-256.
    pub sha256: [u8; 32],
}

/// Why a reply was not taken. The question is as it was.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum ReplyRefused {
    /// The window asks no question of that number any more.
    #[error("the question has ended")]
    Ended,
    /// Only a person answers the question: the system cannot take its dialog down, or they have
    /// chosen and it is being done.
    #[error(
        "only a person answers this question now: the system cannot close its dialog, or they have chosen"
    )]
    TheSystems,
    /// The reply answers another kind of question, or cannot answer this one.
    #[error("{0}")]
    CannotHave(String),
    /// This platform has no paths.
    #[error("an application on this platform is given no paths")]
    NoPaths,
    /// Too much other work runs; the reply may be sent again.
    #[error("too much work runs off the owner thread")]
    Busy,
}

/// A question a window asks now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingQuestion {
    /// Its number.
    pub number: QuestionNumber,
    /// What is asked.
    pub question: Question,
    /// Whether the system shows it. If not, it waits for the runtime's client.
    pub shown: bool,
    /// Whether a client may answer it: not one the system shows and cannot take down.
    pub answerable: bool,
}

/// A capability's open questions, read where they are kept.
///
/// Owner thread only. No method is called with a borrow of the implementer's held.
pub trait Asks: 'static {
    /// The question `window` asks.
    fn open_in(&self, window: WindowId) -> Option<PendingQuestion>;

    /// The number of the question `window` asks, without reading it.
    fn number_in(&self, window: WindowId) -> Option<QuestionNumber>;

    /// Answers question `number` of `window`, in the order answers arrive, the system's among them.
    /// `heard` is resolved at a later owner turn, once the reply was taken or refused.
    /// A question kept from the system stays kept while a reply to it is on its way.
    fn answer(
        &self,
        window: WindowId,
        number: QuestionNumber,
        reply: Reply,
        heard: Resolver<Result<ReplyOutcome, ReplyRefused>>,
    );

    /// Has the system show the question of `window` it was not asked, once no reply to it is on its way
    /// that may still be taken. Where the system shows one only
    /// from a person's gesture, the question ends instead, its caller told that the service is
    /// unavailable.
    fn show(&self, window: WindowId);
}

/// What became of a question.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum QuestionChange {
    /// It was asked.
    Asked(QuestionNumber),
    /// It ended, whatever ended it.
    Ended(QuestionNumber),
}

/// Who may answer a UI runtime's questions beside the system.
///
/// Owner thread only. Called with no borrow of the capability's held.
pub trait Client: 'static {
    /// Whether the client answers the questions of `window`, so that the system is not asked.
    fn answers(&self, window: WindowId) -> bool;

    /// A question of `window` was asked or ended.
    fn changed(&self, window: WindowId, change: QuestionChange);
}

/// Where a capability that asks and the client of one UI runtime meet
/// ([`RuntimeLocals::get_or_default`](super::RuntimeLocals::get_or_default)).
///
/// It keeps neither alive.
#[derive(Default)]
pub struct Questions {
    asks: RefCell<Option<Weak<dyn Asks>>>,
    client: RefCell<Option<Weak<dyn Client>>>,
}

impl Questions {
    /// `asks` keeps the runtime's questions from now on.
    pub fn kept_by(&self, asks: &Rc<dyn Asks>) {
        // A `Weak`'s drop runs no code of the value it named.
        *self.asks.borrow_mut() = Some(Rc::downgrade(asks));
    }

    /// `client` may answer the runtime's questions from now on.
    pub fn answered_by(&self, client: &Rc<dyn Client>) {
        *self.client.borrow_mut() = Some(Rc::downgrade(client));
    }

    /// Who keeps the questions; `None` while nothing asked.
    #[must_use]
    pub fn asks(&self) -> Option<Rc<dyn Asks>> {
        self.asks.borrow().as_ref()?.upgrade()
    }

    /// Who may answer them; `None` for the system alone.
    #[must_use]
    pub fn client(&self) -> Option<Rc<dyn Client>> {
        self.client.borrow().as_ref()?.upgrade()
    }
}

impl fmt::Debug for Questions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Questions")
            .field("asks", &self.asks.borrow().is_some())
            .field("client", &self.client.borrow().is_some())
            .finish()
    }
}
