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

/// What became of the recording that was saved last: where it is, or why it is nowhere.
pub(super) type Saved = Option<(Take, Result<Arc<str>, Arc<str>>)>;

/// Writes a sheet to a file.
pub(super) struct Saving {
    pub(super) saved: Signal<Saved>,
    dialogs: Result<FileDialogs, Unsupported>,
    hands: Option<(Background, AsyncDriver)>,
    writer: WriterSource,
    /// What is being saved, with the dialog that asks where.
    task: RefCell<Option<TaskToken>>,
}

impl Saving {
    pub(super) fn new(ctx: &dyn LifecycleContext) -> Rc<Self> {
        let background = ctx.capability::<BackgroundCapability>().ok();
        Rc::new(Self {
            saved: ctx.signal(None),
            dialogs: ctx.capability::<FileDialogCapability>(),
            hands: background.zip(ctx.async_driver()),
            writer: ctx.writer_source(),
            task: RefCell::default(),
        })
    }

    /// Asks where, and writes what the sheet holds now there. One that is asked of already is
    /// asked of anew.
    pub(super) fn save(
        &self,
        ctx: &mut EventContext<'_>,
        sheet: &Sheet,
    ) -> Result<(), SignalError> {
        let take = sheet.take;
        let (dialogs, (background, tasks)) = match (&self.dialogs, &self.hands) {
            (Ok(dialogs), Some(hands)) => (dialogs.clone(), hands.clone()),
            (Err(why), _) => return self.saved.set(ctx, Some((take, Err(said(why))))),
            (_, None) => {
                let why = "this window has no background work to write it with";
                return self.saved.set(ctx, Some((take, Err(said(why)))));
            }
        };
        self.saved.set_if_changed(ctx, None)?;
        let (read, saved, writer) = (Arc::clone(&sheet.read), self.saved, self.writer.clone());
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
                        // The window goes, and nobody is left to be told.
                        Err(_) => return,
                    }
                }
                Err(why) => Some(Err(said(why))),
            };
            // Refused only once the pane has gone, and this task goes with it.
            let _ = writer.write(|ctx| saved.set(ctx, answer.map(|answer| (take, answer))));
        }));
        // The one before it may hold the window's dialog, and is dropped before this one is run.
        let before = self.task.replace(Some(task));
        drop(before);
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
        Err(why) => Some(Err(said(why))),
    }
}

fn said(why: impl std::fmt::Display) -> Arc<str> {
    format!("Not saved: {why}").into()
}
