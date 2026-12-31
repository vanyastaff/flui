//! The window of a time line that was saved: the pane of the time line, with no app.

use std::path::Path;

use flui::prelude::*;
use flui_driver::time_line::TimeLine;

use super::themed;
use super::work_pane::WorkPane;
use crate::desk::Desk;
use crate::tree::Stage;
use crate::work::{Sheet, Take};

/// A time line that `flui inspect` saved to a file, as an application's root view.
#[derive(Debug, Clone, StatefulView)]
#[view(always_rebuild)]
pub struct SavedTimeLine {
    sheet: Sheet,
}

impl SavedTimeLine {
    /// The time line in the file at `path`.
    ///
    /// # Errors
    ///
    /// As [`TimeLine::open`].
    pub fn open(path: impl AsRef<Path>) -> flui_driver::Result<Self> {
        let read = TimeLine::open(path)?;
        let stage = Stage {
            run: None,
            window: read.window(),
        };
        Ok(Self {
            sheet: Sheet::of(Take::next(stage), &read),
        })
    }
}

/// The desk of a mounted [`SavedTimeLine`].
#[derive(Debug)]
pub struct SavedTimeLineState {
    desk: Desk,
}

impl StatefulView for SavedTimeLine {
    type State = SavedTimeLineState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> SavedTimeLineState {
        SavedTimeLineState {
            desk: Desk::of(ctx, self.sheet.clone()),
        }
    }
}

impl ViewState<SavedTimeLine> for SavedTimeLineState {
    fn build(&self, _view: &SavedTimeLine, _ctx: &dyn BuildContext) -> impl IntoView {
        let desk = self.desk.clone();
        themed(Scaffold::new().body(WorkPane { desk }))
    }
}
