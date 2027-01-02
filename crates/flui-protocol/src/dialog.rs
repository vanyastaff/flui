//! What a window asks a person, and a client's answer to it (`window.dialog`, `dialog.set_answerer`,
//! `dialog.answer`, `dialog.answer_path`, ADR-0558).
//!
//! An application that opens a file dialog or a message box asks a question, one a window at a time.
//! The system shows it, unless the window's driver took the questions of that window; either way the
//! driver reads what is asked and may answer it. While it is open the window takes no other act.
//!
//! What a question says is an application's text and a person's paths; what an answer holds is a file.
//! [`FileBytes`] prints as a length alone.

use std::fmt;
use std::num::NonZeroU32;
use std::str::FromStr;

use crate::tree::{ParseHandleError, WindowId};
use crate::version::canonical_decimal;

/// The most bytes the files of one [`DialogAnswer`] hold together. In base64 and with their names they
/// stay under the longest line of the protocol
/// ([`MAX_LINE`](crate::framing::MAX_LINE)).
pub const MAX_ANSWER_BYTES: usize = 512 * 1024;

/// The most files one [`DialogAnswer`] gives, and the most paths one [`DialogAnswerPathParams`].
pub const MAX_ANSWER_FILES: usize = 1024;

/// The most bytes of text one [`OpenDialog`] carries; the rest is counted in
/// [`OpenDialog::text_omitted`].
pub const MAX_QUESTION_TEXT: usize = 64 * 1024;

/// A dialog of a window, `d3` on the wire. The app numbers its dialogs from 1 in the order they are
/// asked, whichever window asks, and anew in every run of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DialogId(NonZeroU32);

impl DialogId {
    /// The dialog numbered `number`.
    #[must_use]
    pub const fn new(number: NonZeroU32) -> Self {
        Self(number)
    }

    /// Its number.
    #[must_use]
    pub const fn get(self) -> NonZeroU32 {
        self.0
    }
}

impl fmt::Display for DialogId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "d{}", self.0)
    }
}

impl FromStr for DialogId {
    type Err = ParseHandleError;

    /// Only the spelling [`Display`](fmt::Display) writes, with no leading zero.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.strip_prefix('d')
            .and_then(canonical_decimal::<u32>)
            .and_then(NonZeroU32::new)
            .map(Self)
            .ok_or_else(|| {
                ParseHandleError::new(text, "a dialog as the app writes it, such as `d3`")
            })
    }
}

crate::tree::handle_text!(DialogId, "^d[1-9][0-9]*$");

vocabulary! {
    /// Who is asked a window's questions first.
    #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum Answerer {
        /// The system shows each dialog, and a person answers it.
        #[default]
        System => "system",
        /// The window's driver answers, and the system shows none.
        Client => "client",
    }
}

/// `dialog.set_answerer`: who is asked the window's questions from now on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AnswererParams {
    /// The window.
    pub window: WindowId,
    /// `client`: the system is not asked, and each question waits for `dialog.answer`. `system`: the
    /// system is asked, and shows a question that waits now.
    pub answerer: Answerer,
}

impl AnswererParams {
    /// `answerer` is asked the questions of `window`.
    #[must_use]
    pub const fn new(window: WindowId, answerer: Answerer) -> Self {
        Self { window, answerer }
    }
}

/// What `window.dialog` answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DialogReading {
    /// Who is asked the window's next questions.
    pub answerer: Answerer,
    /// The dialog open now; absent when the window asks nothing.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub open: Option<OpenDialog>,
}

impl DialogReading {
    /// `answerer` is asked, and `open` is asked now.
    #[must_use]
    pub const fn new(answerer: Answerer, open: Option<OpenDialog>) -> Self {
        Self { answerer, open }
    }
}

/// A dialog a window has open.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenDialog {
    /// The dialog, which an answer names.
    pub dialog: DialogId,
    /// What it asks.
    pub question: Question,
    /// Whether the system shows it. If not, it waits for the driver's answer.
    pub shown: bool,
    /// Whether `dialog.answer` can answer it. The system keeps some dialogs on screen whatever the
    /// application does, a page's file picker above all, and those a person answers.
    pub answerable: bool,
    /// How many bytes of the question's text are left out, past [`MAX_QUESTION_TEXT`].
    pub text_omitted: u64,
}

impl OpenDialog {
    /// Dialog `dialog`, asking `question` in full, shown by the system and open to an answer.
    #[must_use]
    pub const fn new(dialog: DialogId, question: Question) -> Self {
        Self {
            dialog,
            question,
            shown: true,
            answerable: true,
            text_omitted: 0,
        }
    }

    /// Whether the system shows it.
    #[must_use]
    pub const fn shown(mut self, shown: bool) -> Self {
        self.shown = shown;
        self
    }

    /// Whether it can be answered by a client.
    #[must_use]
    pub const fn answerable(mut self, answerable: bool) -> Self {
        self.answerable = answerable;
        self
    }

    /// `bytes` of its text are left out.
    #[must_use]
    pub const fn text_omitted(mut self, bytes: u64) -> Self {
        self.text_omitted = bytes;
        self
    }
}

/// What a dialog asks.
///
/// `{"kind": "message", "message": "Save changes?", …}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(tag = "kind", rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum Question {
    /// Which files, or which folder, to open.
    Open(OpenQuestion),
    /// Where to save.
    Save(SaveQuestion),
    /// Which button of a message to press.
    Message(MessageQuestion),
    /// A kind this build of the protocol does not know.
    #[cfg_attr(feature = "serde", serde(other))]
    Unknown,
}

macro_rules! text_field {
    ($($(#[$meta:meta])* $field:ident),+ $(,)?) => {$(
        $(#[$meta])*
        #[must_use]
        pub fn $field(mut self, $field: Option<String>) -> Self {
            self.$field = $field;
            self
        }
    )+};
}

/// Which files, or which folder, to open.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OpenQuestion {
    /// The dialog's title.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub title: Option<String>,
    /// The folder it opens in, on the application's machine.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub directory: Option<String>,
    /// The accepting button's label.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub accept_label: Option<String>,
    /// The kinds of file offered, the selected one first; none when any file is taken.
    pub filters: Vec<DialogFilter>,
    /// Whether a folder is asked for, not files.
    pub folders: bool,
    /// Whether several may be given.
    pub multiple: bool,
    /// The most bytes given files may hold together.
    pub max_bytes: u64,
    /// The most files a given folder may hold.
    pub max_entries: u64,
}

impl OpenQuestion {
    /// Asks for one file of any kind, of at most `max_bytes`, or a folder of at most `max_entries`
    /// files.
    #[must_use]
    pub fn new(max_bytes: u64, max_entries: u64) -> Self {
        Self {
            max_bytes,
            max_entries,
            ..Self::default()
        }
    }

    text_field! {
        /// The dialog's title.
        title,
        /// The folder it opens in.
        directory,
        /// The accepting button's label.
        accept_label,
    }

    /// The kinds of file offered.
    #[must_use]
    pub fn filters(mut self, filters: Vec<DialogFilter>) -> Self {
        self.filters = filters;
        self
    }

    /// Whether a folder is asked for, and whether several may be given.
    #[must_use]
    pub const fn takes(mut self, folders: bool, multiple: bool) -> Self {
        self.folders = folders;
        self.multiple = multiple;
        self
    }
}

/// Where to save.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SaveQuestion {
    /// The dialog's title.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub title: Option<String>,
    /// The folder it opens in, on the application's machine.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub directory: Option<String>,
    /// The file name it proposes.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub suggested_name: Option<String>,
    /// The accepting button's label.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub accept_label: Option<String>,
    /// The kinds of file offered, the selected one first.
    pub filters: Vec<DialogFilter>,
    /// How many bytes the save writes. Absent when the application writes the file itself, which takes
    /// a path (`dialog.answer_path`).
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub contents_bytes: Option<u64>,
}

impl SaveQuestion {
    /// Asks where to save `contents_bytes`, or where the application may write.
    #[must_use]
    pub fn new(contents_bytes: Option<u64>) -> Self {
        Self {
            contents_bytes,
            ..Self::default()
        }
    }

    text_field! {
        /// The dialog's title.
        title,
        /// The folder it opens in.
        directory,
        /// The file name it proposes.
        suggested_name,
        /// The accepting button's label.
        accept_label,
    }

    /// The kinds of file offered.
    #[must_use]
    pub fn filters(mut self, filters: Vec<DialogFilter>) -> Self {
        self.filters = filters;
        self
    }
}

/// A kind of file a dialog offers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DialogFilter {
    /// Its name.
    pub name: String,
    /// The extensions it takes, without the dot.
    pub extensions: Vec<String>,
    /// The file names it takes.
    pub file_names: Vec<String>,
    /// The MIME types it takes.
    pub mime_types: Vec<String>,
    /// Whether it takes every file.
    pub all_files: bool,
}

impl DialogFilter {
    /// `name`, which takes nothing yet.
    #[must_use]
    pub fn new(name: String) -> Self {
        Self {
            name,
            ..Self::default()
        }
    }

    /// Takes files of `extensions`, named `file_names` or of `mime_types`.
    #[must_use]
    pub fn takes(
        mut self,
        extensions: Vec<String>,
        file_names: Vec<String>,
        mime_types: Vec<String>,
    ) -> Self {
        self.extensions = extensions;
        self.file_names = file_names;
        self.mime_types = mime_types;
        self
    }

    /// Whether it takes every file.
    #[must_use]
    pub const fn all_files(mut self, all_files: bool) -> Self {
        self.all_files = all_files;
        self
    }
}

/// Which button of a message to press.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct MessageQuestion {
    /// The box's title.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub title: Option<String>,
    /// The message.
    pub message: String,
    /// More about it.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub detail: Option<String>,
    /// How serious it is.
    pub level: MessageLevel,
    /// The buttons, in the order the box reads them.
    pub buttons: Vec<ButtonOffered>,
    /// The button the Return key presses.
    pub default: DialogButton,
}

impl MessageQuestion {
    /// `message`, with `buttons` of which Return presses `default`.
    #[must_use]
    pub const fn new(
        level: MessageLevel,
        message: String,
        buttons: Vec<ButtonOffered>,
        default: DialogButton,
    ) -> Self {
        Self {
            title: None,
            message,
            detail: None,
            level,
            buttons,
            default,
        }
    }

    text_field! {
        /// The box's title.
        title,
        /// More about the message.
        detail,
    }
}

vocabulary! {
    /// How serious a message is.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum MessageLevel {
        /// Something to know.
        Info => "info",
        /// Something that may go wrong.
        Warning => "warning",
        /// Something that went wrong.
        Error => "error",
    }
}

vocabulary! {
    /// A button of a message.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    #[cfg_attr(
        feature = "serde",
        derive(serde::Serialize, serde::Deserialize),
        serde(rename_all = "snake_case")
    )]
    #[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
    pub enum DialogButton {
        /// Accepts.
        Ok => "ok",
        /// Cancels.
        Cancel => "cancel",
        /// Yes.
        Yes => "yes",
        /// No.
        No => "no",
    }
}

/// A button a message offers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ButtonOffered {
    /// Which button, as an answer names it.
    pub button: DialogButton,
    /// What the application wrote on it; absent for the system's own word.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub label: Option<String>,
}

impl ButtonOffered {
    /// `button`, with `label` written on it.
    #[must_use]
    pub const fn new(button: DialogButton, label: Option<String>) -> Self {
        Self { button, label }
    }
}

/// `dialog.answer`: answers a dialog as the person would.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DialogAnswerParams {
    /// The window.
    pub window: WindowId,
    /// The dialog, as `window.dialog` or `window.dialog_opened` names it.
    pub dialog: DialogId,
    /// The answer.
    pub answer: DialogAnswer,
}

impl DialogAnswerParams {
    /// `answer` to `dialog` of `window`.
    #[must_use]
    pub const fn new(window: WindowId, dialog: DialogId, answer: DialogAnswer) -> Self {
        Self {
            window,
            dialog,
            answer,
        }
    }
}

/// An answer that names nothing on the application's machine.
///
/// `"cancelled"`, `{"button": "yes"}`, `{"files": [{"name": "a.txt", "contents": "aGk="}]}`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub enum DialogAnswer {
    /// The person leaves the dialog.
    Cancelled,
    /// Presses this button of a message.
    Button(DialogButton),
    /// Opens these files.
    Files(
        #[cfg_attr(feature = "serde", serde(deserialize_with = "bounded_files"))]
        #[cfg_attr(feature = "schemars", schemars(length(max = MAX_ANSWER_FILES)))]
        Vec<FileGiven>,
    ),
    /// Opens a folder of these files.
    Folder(FolderGiven),
    /// Takes the save under this name. Nothing is written: the answer says how many bytes the
    /// application gave and their digest.
    SaveAs(SaveAs),
}

impl DialogAnswer {
    /// How many bytes its files hold together.
    #[must_use]
    pub fn contents_bytes(&self) -> usize {
        let files = match self {
            Self::Files(files) => files,
            Self::Folder(folder) => &folder.files,
            _ => return 0,
        };
        (files.iter()).fold(0, |sum, file| sum.saturating_add(file.contents.len()))
    }
}

/// Why an answer is refused whose files hold more than [`MAX_ANSWER_BYTES`] together.
#[cfg(feature = "serde")]
const TOO_LARGE: &str = "the files of one answer hold at most 512 KiB together; a larger one is \
                         given by its path (dialog.answer_path)";

/// The files of an answer, read up to [`MAX_ANSWER_FILES`] of [`MAX_ANSWER_BYTES`] together.
#[cfg(feature = "serde")]
fn bounded_files<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<FileGiven>, D::Error> {
    let weight = crate::bounded::Weight {
        of: |file: &FileGiven| file.contents.len(),
        most: MAX_ANSWER_BYTES,
        refusal: TOO_LARGE,
    };
    crate::bounded::at_most_weighing::<D, FileGiven, MAX_ANSWER_FILES>(d, "files", weight)
}

/// The paths of an answer, read up to [`MAX_ANSWER_FILES`].
#[cfg(feature = "serde")]
fn bounded_paths<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    crate::bounded::at_most::<D, String, MAX_ANSWER_FILES>(d, "paths")
}

/// A folder an answer gives.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FolderGiven {
    /// The folder's name.
    pub name: String,
    /// Its files, each named by its path from the folder, with `/`.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "bounded_files"))]
    #[cfg_attr(feature = "schemars", schemars(length(max = MAX_ANSWER_FILES)))]
    pub files: Vec<FileGiven>,
}

impl FolderGiven {
    /// The folder `name` of `files`.
    #[must_use]
    pub const fn new(name: String, files: Vec<FileGiven>) -> Self {
        Self { name, files }
    }
}

/// A file an answer gives.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FileGiven {
    /// Its name.
    pub name: String,
    /// What it holds.
    pub contents: FileBytes,
}

impl FileGiven {
    /// The file `name` holding `contents`.
    #[must_use]
    pub const fn new(name: String, contents: Vec<u8>) -> Self {
        Self {
            name,
            contents: FileBytes(contents),
        }
    }
}

/// The bytes of a file, in base64 on the wire.
#[derive(Clone, PartialEq, Eq, Default)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[cfg_attr(feature = "schemars", schemars(transparent))]
pub struct FileBytes(
    #[cfg_attr(
        feature = "schemars",
        schemars(with = "String", extend("contentEncoding" = "base64"))
    )]
    Vec<u8>,
);

impl FileBytes {
    /// How many.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the file is empty.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The bytes.
    #[must_use]
    pub fn as_slice(&self) -> &[u8] {
        &self.0
    }

    /// The bytes, given up.
    #[must_use]
    pub fn into_vec(self) -> Vec<u8> {
        self.0
    }
}

impl fmt::Debug for FileBytes {
    /// The length alone: the bytes are a person's file.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FileBytes({} bytes)", self.0.len())
    }
}

#[cfg(feature = "serde")]
impl serde::Serialize for FileBytes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use base64::Engine as _;
        s.serialize_str(&base64::engine::general_purpose::STANDARD.encode(&self.0))
    }
}

#[cfg(feature = "serde")]
impl<'de> serde::Deserialize<'de> for FileBytes {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use base64::Engine as _;
        let text = <std::borrow::Cow<'de, str>>::deserialize(d)?;
        // Before it is decoded: what it would hold is known by its length.
        if text.len() > MAX_ANSWER_BYTES.div_ceil(3) * 4 {
            return Err(serde::de::Error::custom(TOO_LARGE));
        }
        base64::engine::general_purpose::STANDARD
            .decode(text.as_bytes())
            .map(Self)
            .map_err(|_| serde::de::Error::custom("a file's contents are base64, padded"))
    }
}

/// The name a save is taken under.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SaveAs {
    /// The file's name.
    pub name: String,
    /// Which of the question's filters is selected, counted from 0.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub filter: Option<u32>,
}

impl SaveAs {
    /// Under `name`, with no filter selected.
    #[must_use]
    pub const fn new(name: String) -> Self {
        Self { name, filter: None }
    }

    /// Filter `filter` is selected.
    #[must_use]
    pub const fn filter(mut self, filter: u32) -> Self {
        self.filter = Some(filter);
        self
    }
}

/// `dialog.answer_path`: answers a file dialog with paths on the application's machine, which it
/// reads or writes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DialogAnswerPathParams {
    /// The window.
    pub window: WindowId,
    /// The dialog.
    pub dialog: DialogId,
    /// Absolute paths: the files or the folder to open, or the one file to save to.
    #[cfg_attr(feature = "serde", serde(deserialize_with = "bounded_paths"))]
    #[cfg_attr(feature = "schemars", schemars(length(max = MAX_ANSWER_FILES)))]
    pub paths: Vec<String>,
    /// For a save, which of the question's filters is selected, counted from 0.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub filter: Option<u32>,
}

impl DialogAnswerPathParams {
    /// `paths` to `dialog` of `window`.
    #[must_use]
    pub const fn new(window: WindowId, dialog: DialogId, paths: Vec<String>) -> Self {
        Self {
            window,
            dialog,
            paths,
            filter: None,
        }
    }

    /// Filter `filter` of a save is selected.
    #[must_use]
    pub const fn filter(mut self, filter: u32) -> Self {
        self.filter = Some(filter);
        self
    }
}

/// What an answer that was taken came to: the application has it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DialogAnswered {
    /// For [`DialogAnswer::SaveAs`], what the application saved.
    #[cfg_attr(
        feature = "serde",
        serde(default, skip_serializing_if = "Option::is_none")
    )]
    pub saved: Option<SavedContents>,
}

impl DialogAnswered {
    /// The answer was taken; `saved` is what a save gave.
    #[must_use]
    pub const fn new(saved: Option<SavedContents>) -> Self {
        Self { saved }
    }
}

/// What an application saved, without the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SavedContents {
    /// How many bytes.
    pub bytes: u64,
    /// Their SHA-256, in lower-case hexadecimal.
    pub sha256: String,
}

impl SavedContents {
    /// `bytes` bytes of the digest `sha256`.
    #[must_use]
    pub const fn new(bytes: u64, sha256: String) -> Self {
        Self { bytes, sha256 }
    }
}

/// `window.dialog_opened` and `window.dialog_closed`: a dialog of a window opened, or ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schemars", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DialogEvent {
    /// The window.
    pub window: WindowId,
    /// The dialog; `window.dialog` says what it asks.
    pub dialog: DialogId,
}

impl DialogEvent {
    /// `dialog` of `window`.
    #[must_use]
    pub const fn new(window: WindowId, dialog: DialogId) -> Self {
        Self { window, dialog }
    }
}
