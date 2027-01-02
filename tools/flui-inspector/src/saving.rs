//! The time line written to a file that the person names, which `flui inspect --profile` and
//! `ui.perfetto.dev` open.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use flui::platform::Unsupported;
use flui::prelude::*;
use flui::scheduler::{AsyncDriver, TaskToken};
use flui::services::system::dialog::{
    FileDialogCapability, FileDialogs, FileFilter, SaveRequest, SaveResult,
};
use flui::view::background::{Background, BackgroundCapability};
use flui::view::{SignalError, SignalWriteExt, WriterSource};

use crate::work::{Sheet, Take};

/// How the last saving stands.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SaveStatus {
    /// Nothing was asked for, or it was called off.
    Nothing,
    /// The person is asked where, or the file is made or written.
    Underway,
    /// That recording is in a file, in words, or is not and why.
    Done(Take, Result<Arc<str>, Arc<str>>),
}

/// Writes a sheet to a file, one at a time. It is the window's and not a pane's: a person who goes
/// to another tab meanwhile finds the answer when they come back.
#[derive(Debug)]
pub(crate) struct Saving {
    pub(crate) save_status: Signal<SaveStatus>,
    dialogs: Result<FileDialogs, Unsupported>,
    hands: Option<(Background, AsyncDriver)>,
    writer: WriterSource,
    /// What is being saved, with the dialog that asks where.
    task: RefCell<Option<TaskToken>>,
}

impl Saving {
    pub(crate) fn new(ctx: &dyn LifecycleContext) -> Rc<Self> {
        let background = ctx.capability::<BackgroundCapability>().ok();
        Rc::new(Self {
            save_status: ctx.signal(SaveStatus::Nothing),
            dialogs: ctx.capability::<FileDialogCapability>(),
            hands: background.zip(ctx.async_driver()),
            writer: ctx.writer_source(),
            task: RefCell::default(),
        })
    }

    /// Asks where, and writes what `sheet` holds there, unless another is being saved.
    pub(crate) fn save(
        &self,
        ctx: &mut EventContext<'_>,
        sheet: &Sheet,
    ) -> Result<(), SignalError> {
        if self
            .save_status
            .peek(ctx, |save_status| *save_status == SaveStatus::Underway)?
        {
            return Ok(());
        }
        let take = sheet.take;
        let (dialogs, (background, tasks)) = match (&self.dialogs, &self.hands) {
            (Ok(dialogs), Some(hands)) => (dialogs.clone(), hands.clone()),
            (Err(why), _) => {
                return self
                    .save_status
                    .set(ctx, SaveStatus::Done(take, Err(not_saved(why))));
            }
            (_, None) => {
                let why = "this window has no background work to write it with";
                return self
                    .save_status
                    .set(ctx, SaveStatus::Done(take, Err(not_saved(why))));
            }
        };
        self.save_status.set(ctx, SaveStatus::Underway)?;
        let (read, save_status, writer) = (
            Arc::clone(&sheet.read),
            self.save_status,
            self.writer.clone(),
        );
        let task = tasks.spawn_local(Box::pin(async move {
            // The text of a long time line takes a moment.
            let file = background.compute(move || read.to_file()).into_future();
            let answer = match file.await {
                Ok(file) => {
                    let request = SaveRequest::new()
                        .title("Save the time line")
                        .suggested_name("time-line.json")
                        .filter(FileFilter::new("Time line").extension("json"))
                        .contents(file);
                    match dialogs.save(request).into_future().await {
                        Ok(answer) => told(answer),
                        // The window has gone, or the system dropped the question unanswered.
                        Err(why) => Some(Err(not_saved(why))),
                    }
                }
                Err(why) => Some(Err(not_saved(why))),
            };
            let answer =
                answer.map_or(SaveStatus::Nothing, |answer| SaveStatus::Done(take, answer));
            // Refused only once the inspector's element has gone, and this task goes with it.
            let _ = writer.write(|ctx| save_status.set(ctx, answer));
        }));
        // The one before it has answered.
        let answered = self.task.replace(Some(task));
        drop(answered);
        Ok(())
    }
}

/// What the person is told of `answer`; nothing where they called it off.
fn told(answer: SaveResult) -> Option<Result<Arc<str>, Arc<str>>> {
    match answer {
        Ok(Some(location)) => {
            let file = location.file();
            // Only a browser names none, and the inspector is no web page.
            let place = file
                .path()
                .map_or_else(String::new, |path| format!(" as {}", path.display()));
            Some(Ok(format!("Saved{place}").into()))
        }
        Ok(None) => None,
        Err(why) => Some(Err(not_saved(why))),
    }
}

fn not_saved(why: impl std::fmt::Display) -> Arc<str> {
    format!("Not saved: {why}").into()
}
