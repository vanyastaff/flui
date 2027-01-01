//! The dialogs' requests as the questions a client reads, and a client's reply as the answer the
//! request takes (ADR-0558).
//!
//! A reply is held to the rule of a provider's answer before the question ends, so that one the
//! question cannot have is refused to the client and never reaches the application.

use std::path::Path;
use std::sync::Arc;

use flui_platform::capability::questions::{
    FileGiven, FilterOffered, MessageButton, MessageQuestion, MessageSeverity, OpenQuestion,
    Question, Reply, ReplyRefused, SaveQuestion,
};

use super::{
    FileFilter, FolderFile, FolderPath, MessageAnswer, MessageBoxRequest, MessageButtons,
    MessageLevel, OpenAnswerRule, OpenRequest, PickedFile, Picks, SaveLocation, SaveRequest,
};

/// What a client's reply gives the caller, and the contents of a save that is written nowhere.
pub(super) type Read<T> = Result<(T, Option<Arc<[u8]>>), ReplyRefused>;

fn cannot(why: impl Into<String>) -> ReplyRefused {
    ReplyRefused::CannotHave(why.into())
}

fn offered(filters: &[FileFilter]) -> Vec<FilterOffered> {
    (filters.iter())
        .map(|filter| FilterOffered {
            name: filter.name().to_owned(),
            extensions: filter.extensions().to_vec(),
            file_names: filter.file_names().to_vec(),
            mime_types: filter.mime_types().to_vec(),
            all_files: filter.is_all_files(),
        })
        .collect()
}

pub(super) fn open(request: &OpenRequest) -> Question {
    Question::Open(OpenQuestion {
        title: request.title.clone(),
        directory: request.directory.clone(),
        accept_label: request.accept_label.clone(),
        filters: offered(&request.filters),
        folders: request.picks_folders(),
        multiple: request.is_multiple(),
        max_bytes: request.max_bytes,
        max_entries: request.max_entries,
    })
}

pub(super) fn save(request: &SaveRequest) -> Question {
    Question::Save(SaveQuestion {
        title: request.title.clone(),
        directory: request.directory.clone(),
        suggested_name: request.suggested_name.clone(),
        accept_label: request.accept_label.clone(),
        filters: offered(&request.filters),
        contents_len: request.contents.as_ref().map(|contents| contents.len()),
    })
}

pub(super) fn message(request: &MessageBoxRequest) -> Question {
    Question::Message(MessageQuestion {
        title: request.title.clone(),
        message: request.message.clone(),
        detail: request.detail.clone(),
        level: match request.level {
            MessageLevel::Info => MessageSeverity::Info,
            MessageLevel::Warning => MessageSeverity::Warning,
            MessageLevel::Error => MessageSeverity::Error,
        },
        buttons: (request.buttons.answers().iter())
            .map(|&answer| (button(answer), request.label(answer).map(str::to_owned)))
            .collect(),
        default: button(request.default_answer()),
    })
}

const fn button(answer: MessageAnswer) -> MessageButton {
    match answer {
        MessageAnswer::Ok => MessageButton::Ok,
        MessageAnswer::Cancel => MessageButton::Cancel,
        MessageAnswer::Yes => MessageButton::Yes,
        MessageAnswer::No => MessageButton::No,
    }
}

fn file(given: FileGiven) -> Result<PickedFile, ReplyRefused> {
    let FileGiven { name, contents } = given;
    PickedFile::try_from_contents(name.as_str(), contents)
        .ok_or_else(|| cannot(format!("`{name}` is not a file name")))
}

fn at(path: &Path) -> Result<PickedFile, ReplyRefused> {
    PickedFile::try_new(path)
        .ok_or_else(|| cannot(format!("`{}` is not an absolute path", path.display())))
}

/// `reply` as the answer of an open dialog held to `rule`.
pub(super) fn read_open(rule: &OpenAnswerRule, reply: Reply) -> Read<Option<Picks>> {
    let picked = match reply {
        Reply::Cancelled => return Ok((None, None)),
        Reply::Files(files) if !rule.folders => {
            files.into_iter().map(file).collect::<Result<_, _>>()?
        }
        Reply::Folder { name, files } if rule.folders => {
            let files = (files.into_iter())
                .map(|given| {
                    FolderPath::try_new(&given.name)
                        .map(|path| FolderFile::new(path, given.contents))
                        .ok_or_else(|| {
                            cannot(format!(
                                "`{}` is not the path of a file in a folder",
                                given.name
                            ))
                        })
                })
                .collect::<Result<_, _>>()?;
            vec![PickedFile::try_from_folder(name, files).ok_or_else(|| {
                cannot("the folder's name is not one, or two of its files have one path")
            })?]
        }
        Reply::Paths(paths) => paths
            .iter()
            .map(|path| at(path))
            .collect::<Result<_, _>>()?,
        _ if rule.folders => return Err(cannot("this question asks for a folder to open")),
        _ => return Err(cannot("this question asks for files to open")),
    };
    let picks = Picks::try_new(picked)
        .ok_or_else(|| cannot("nothing is given; a question is left by cancelling it"))?;
    if !rule.multiple && picks.len() > 1 {
        return Err(cannot("this question takes one, and several are given"));
    }
    rule.admit(&picks)
        .map_err(|error| cannot(error.to_string()))?;
    Ok((Some(picks), None))
}

/// `reply` as the answer of a save dialog that offered `filters` filters and writes `contents`.
pub(super) fn read_save(
    filters: usize,
    contents: Option<&Arc<[u8]>>,
    reply: Reply,
) -> Read<Option<SaveLocation>> {
    let (file, filter, unwritten) = match reply {
        Reply::Cancelled => return Ok((None, None)),
        Reply::SaveAs { name, filter } => {
            let contents = contents.ok_or_else(|| {
                cannot("the application writes this file itself, so it takes a path")
            })?;
            let given = FileGiven {
                name,
                contents: Arc::clone(contents),
            };
            (file(given)?, filter, Some(Arc::clone(contents)))
        }
        Reply::SaveTo { path, filter } => (at(&path)?, filter, None),
        _ => return Err(cannot("this question asks where to save")),
    };
    if filter.is_some_and(|index| index >= filters) {
        return Err(cannot(format!("this question offers {filters} filters")));
    }
    Ok((Some(SaveLocation::new(file, filter)), unwritten))
}

/// `reply` as the answer of a message box with `buttons`.
pub(super) fn read_message(buttons: MessageButtons, reply: &Reply) -> Read<MessageAnswer> {
    let answer = match reply {
        Reply::Button(MessageButton::Ok) => MessageAnswer::Ok,
        Reply::Button(MessageButton::Cancel) => MessageAnswer::Cancel,
        Reply::Button(MessageButton::Yes) => MessageAnswer::Yes,
        Reply::Button(MessageButton::No) => MessageAnswer::No,
        // What closing the box answers.
        Reply::Cancelled => match buttons {
            MessageButtons::Ok => MessageAnswer::Ok,
            MessageButtons::OkCancel | MessageButtons::YesNoCancel => MessageAnswer::Cancel,
            MessageButtons::YesNo => {
                return Err(cannot("this message has no way out but one of its buttons"));
            }
        },
        _ => return Err(cannot("this question asks for a button")),
    };
    if !buttons.admits(answer) {
        return Err(cannot("the message has no such button"));
    }
    Ok((answer, None))
}

/// What a reply names on this machine, looked at off the owner thread before the application is
/// given it.
#[cfg(not(target_arch = "wasm32"))]
pub(super) enum NamedItem {
    Files(Vec<std::path::PathBuf>),
    Folders(Vec<std::path::PathBuf>),
    SaveTo(std::path::PathBuf),
}

#[cfg(not(target_arch = "wasm32"))]
impl NamedItem {
    /// What `reply` to `question` names, if it names anything.
    pub(super) fn of(question: &Question, reply: &Reply) -> Option<Self> {
        match (reply, question) {
            (Reply::Paths(paths), Question::Open(asked)) if asked.folders => {
                Some(Self::Folders(paths.clone()))
            }
            (Reply::Paths(paths), Question::Open(_)) => Some(Self::Files(paths.clone())),
            (Reply::SaveTo { path, .. }, Question::Save(_)) => Some(Self::SaveTo(path.clone())),
            _ => None,
        }
    }

    /// Whether each is what the question asks for. A name is resolved again when the application
    /// opens it, as after a system's dialog.
    pub(super) fn look(&self) -> Result<(), ReplyRefused> {
        let find = |path: &Path| {
            std::fs::metadata(path)
                .map_err(|error| cannot(format!("`{}`: {error}", path.display())))
        };
        match self {
            Self::Files(paths) => paths.iter().try_for_each(|path| {
                if find(path)?.is_file() {
                    return Ok(());
                }
                Err(cannot(format!("`{}` is not a file", path.display())))
            }),
            Self::Folders(paths) => paths.iter().try_for_each(|path| {
                if find(path)?.is_dir() {
                    return Ok(());
                }
                Err(cannot(format!("`{}` is not a folder", path.display())))
            }),
            Self::SaveTo(path) => {
                let Some(folder) = path.parent() else {
                    return Err(cannot(format!("`{}` names no file", path.display())));
                };
                if !find(folder)?.is_dir() {
                    return Err(cannot(format!("`{}` is not a folder", folder.display())));
                }
                if std::fs::metadata(path).is_ok_and(|there| !there.is_file()) {
                    return Err(cannot(format!("`{}` is not a file", path.display())));
                }
                Ok(())
            }
        }
    }
}
