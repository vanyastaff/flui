//! A popup of a window, owned by what shows it (ADR-0536 §9).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::{IdMint, PopupId};
use flui_platform::popup::{PopupCommand, PopupEvent, PopupGeneration, PopupShow};
use flui_platform::{AdmissionError, SubmitError, Unsupported, WindowCapability, WindowCommand};

use super::{Shared, WindowHandle, WindowSource};

/// Why a window was not asked to show a popup ([`WindowPopup::show`]).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ShowPopupError {
    /// The window system took the popup away: it is shown no more, and a new
    /// one is opened in its place.
    #[error("the popup was dismissed")]
    Dismissed,
    /// The window refused the request.
    #[error(transparent)]
    Submit(#[from] SubmitError),
}

/// A popup of a window, on a surface of its own past the window's edge
/// ([`WindowHandle::open_popup`]). Dropping it closes the popup. Does not
/// retain the window.
#[must_use = "dropping the popup closes it"]
pub struct WindowPopup {
    shared: Weak<Shared>,
    entry: Rc<Entry>,
}

impl std::fmt::Debug for WindowPopup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowPopup")
            .field("id", &self.entry.id)
            .field("stage", &self.entry.stage.get())
            .finish_non_exhaustive()
    }
}

impl WindowPopup {
    /// The identity the window, its scene and its reports name the popup by.
    #[must_use]
    pub fn id(&self) -> PopupId {
        self.entry.id
    }

    /// Ask the window to show the popup as `show` says, or to move and resize
    /// it there. The id and the generation are this popup's own, whatever
    /// `show` carries: each request is newer than the last, and a report that
    /// answers an older one is not heard.
    ///
    /// # Errors
    /// [`ShowPopupError::Dismissed`] once the window system took the popup
    /// away; [`ShowPopupError::Submit`] with what the window refuses, the
    /// popup then standing as it was asked for last.
    pub fn show(&self, mut show: PopupShow) -> Result<(), ShowPopupError> {
        let before = self.entry.stage.get();
        let generation = match before {
            Stage::Opened => PopupGeneration::FIRST,
            Stage::Asked(last) => last.next(),
            Stage::Dismissed => return Err(ShowPopupError::Dismissed),
        };
        let shared = self.shared.upgrade().filter(|shared| !shared.closed.get());
        let shared = shared.ok_or(SubmitError::Closed)?;
        show.id = self.entry.id;
        show.generation = generation;
        // Before the window is asked: it may answer inside the call.
        self.entry.stage.set(Stage::Asked(generation));
        shared
            .control
            .submit(WindowCommand::Popup(PopupCommand::Show(Box::new(show))))
            .inspect_err(|_| {
                // Unless the window took the popup away inside the call.
                if self.entry.stage.get() == Stage::Asked(generation) {
                    self.entry.stage.set(before);
                }
            })?;
        Ok(())
    }
}

impl Drop for WindowPopup {
    fn drop(&mut self) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        shared.popups.forget(self.entry.id);
        if shared.closed.get() || !matches!(self.entry.stage.get(), Stage::Asked(_)) {
            return;
        }
        let close = WindowCommand::Popup(PopupCommand::Close(self.entry.id));
        if let Err(error) = shared.control.submit(close) {
            tracing::debug!(%error, "the window was not asked to close its popup");
        }
    }
}

/// Where a popup stands with its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The window was not asked to show it yet.
    Opened,
    /// The window was asked last by this request.
    Asked(PopupGeneration),
    /// The window system took it away.
    Dismissed,
}

struct Entry {
    id: PopupId,
    stage: Cell<Stage>,
    /// The owner's code: run with no borrow of the source held.
    heard: Box<dyn Fn(PopupEvent)>,
}

/// The popups of a window that are open.
#[derive(Default)]
pub(super) struct Popups {
    ids: IdMint<PopupId>,
    open: RefCell<Vec<Rc<Entry>>>,
}

impl Popups {
    fn find(&self, id: PopupId) -> Option<Rc<Entry>> {
        let open = self.open.borrow();
        open.iter().find(|entry| entry.id == id).cloned()
    }

    fn forget(&self, id: PopupId) {
        let mut open = self.open.borrow_mut();
        let at = open.iter().position(|entry| entry.id == id);
        let forgotten = at.map(|at| open.remove(at));
        drop(open);
        drop(forgotten);
    }
}

impl WindowHandle {
    /// Open a popup of the window, shown from its first
    /// [`show`](WindowPopup::show) until the returned value is dropped.
    /// `heard` runs on the owner thread with what the window system makes of
    /// it: where it placed the newest request, and, once and last, that it
    /// took the popup away.
    ///
    /// # Errors
    /// [`SubmitError::Admission`] with
    /// [`Unsupported`](AdmissionError::Unsupported) where the window shows no
    /// popup of its own
    /// ([`WindowCapabilities::popups`](flui_platform::WindowCapabilities::popups)),
    /// [`SubmitError::Closed`] once it has closed.
    ///
    /// # Panics
    /// When the window opened as many popups as there are identities.
    pub fn open_popup(
        &self,
        heard: impl Fn(PopupEvent) + 'static,
    ) -> Result<WindowPopup, SubmitError> {
        let shared = self.open()?;
        if let WindowCapability::Absent(absence) = shared.control.state().capabilities.popups() {
            return Err(AdmissionError::from(Unsupported::from(absence)).into());
        }
        let entry = Rc::new(Entry {
            id: shared
                .popups
                .ids
                .next()
                .expect("BUG: a window opens fewer than u64::MAX popups"),
            stage: Cell::new(Stage::Opened),
            heard: Box::new(heard),
        });
        shared.popups.open.borrow_mut().push(Rc::clone(&entry));
        Ok(WindowPopup {
            shared: Rc::downgrade(&shared),
            entry,
        })
    }
}

impl WindowSource {
    /// The window reported `event` of popup `id`: tell the popup's owner. A
    /// report of a popup closed or dismissed since, and a placement that
    /// answers a request older than the last, reach nobody.
    ///
    /// # Panics
    /// With the owner's code, once the popup's own state is settled.
    pub fn popup(&self, id: PopupId, event: PopupEvent) {
        if self.shared.closed.get() {
            return;
        }
        let Some(entry) = self.shared.popups.find(id) else {
            return;
        };
        let Stage::Asked(last) = entry.stage.get() else {
            return;
        };
        match event {
            PopupEvent::Placed { generation, .. } if generation != last => return,
            PopupEvent::Dismissed(_) => entry.stage.set(Stage::Dismissed),
            _ => {}
        }
        (entry.heard)(event);
    }
}
