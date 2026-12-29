//! A view of the system inside a window's interface, owned by what shows it (ADR-0577 §5).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::Size;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{IdMint, NativeViewId, RenderId};
use flui_platform::native_view::{
    FocusSide, NativeViewCommand, NativeViewError, NativeViewEvent, NativeViewMount,
    NativeViewSource,
};
use flui_platform::{AdmissionError, SubmitError, Unsupported, WindowCapability, WindowCommand};

use flui_rendering::layout::SubtreeAnchor;

use super::{Shared, WindowHandle, WindowSource};

/// A view of the system in a window: a web page, a map
/// ([`WindowHandle::open_native_view`]). Dropping it takes the view down once no frame shows it.
/// Does not retain the window.
#[must_use = "dropping the view takes it down"]
pub struct WindowNativeView {
    shared: Weak<Shared>,
    entry: Rc<Entry>,
}

impl std::fmt::Debug for WindowNativeView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowNativeView")
            .field("id", &self.entry.id)
            .field("stage", &self.entry.stage.get())
            .finish_non_exhaustive()
    }
}

impl WindowNativeView {
    /// The identity the window, its frames and its reports name the view by.
    #[must_use]
    pub fn id(&self) -> NativeViewId {
        self.entry.id
    }

    /// Bring the keyboard to the view, from this side of it.
    ///
    /// # Errors
    /// What the window refuses the command with, [`SubmitError::Closed`] once it has closed. A view
    /// that is not made yet, or is gone, is asked nothing.
    pub fn focus(&self, from: FocusSide) -> Result<(), SubmitError> {
        self.ask(NativeViewCommand::Focus(self.entry.id, from))
    }

    /// Take the keyboard back to the window's own content from the view, where it is in it.
    ///
    /// # Errors
    /// Those of [`focus`](Self::focus).
    pub fn unfocus(&self) -> Result<(), SubmitError> {
        self.ask(NativeViewCommand::Unfocus(self.entry.id))
    }

    fn ask(&self, command: NativeViewCommand) -> Result<(), SubmitError> {
        let shared = self.shared.upgrade().filter(|shared| !shared.closed.get());
        let shared = shared.ok_or(SubmitError::Closed)?;
        if self.entry.stage.get() != Stage::Asked {
            return Ok(());
        }
        shared.control.submit(WindowCommand::NativeView(command))
    }
}

impl Drop for WindowNativeView {
    fn drop(&mut self) {
        let before = self.entry.stage.replace(Stage::Gone);
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        shared.native_views.forget(self.entry.id);
        if before == Stage::Asked && !shared.closed.get() {
            let unmount = NativeViewCommand::Unmount(self.entry.id);
            if let Err(error) = shared.control.submit(WindowCommand::NativeView(unmount)) {
                tracing::debug!(%error, "the window was not asked to take its native view down");
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// No layout gave it an area yet.
    Opened,
    /// The window was asked to make it.
    Asked,
    /// It went down, or was dropped.
    Gone,
}

type Listener = Rc<dyn Fn(NativeViewEvent)>;

struct Entry {
    id: NativeViewId,
    source: NativeViewSource,
    stage: Cell<Stage>,
    /// Whether an assistive technology finds what is in the view, as the window was told last.
    is_read: Cell<bool>,
    /// The node whose layout gives the view its first size.
    stands: SubtreeAnchor,
    /// The owner's code, run and dropped with no borrow held. It goes with the last report it can
    /// hear.
    heard: RefCell<Option<Listener>>,
}

impl Entry {
    /// The view is gone for `error`: its owner hears it, and nothing after it.
    fn gone(&self, error: NativeViewError) {
        self.stage.set(Stage::Gone);
        let heard = self.heard.take();
        if let Some(heard) = heard {
            heard(NativeViewEvent::Gone(error));
        }
    }
}

/// The native views of a window.
#[derive(Default)]
pub(super) struct WindowNativeViews {
    ids: IdMint<NativeViewId>,
    open: RefCell<Vec<Rc<Entry>>>,
}

impl WindowNativeViews {
    /// Its `WindowNativeView` keeps the entry, so nothing of the application is dropped here.
    fn forget(&self, id: NativeViewId) {
        self.open.borrow_mut().retain(|entry| entry.id != id);
    }

    /// Lets go of what hears of the views, one at a time: it is the application's.
    pub(super) fn release(&self, first: &mut FirstPanic) {
        for entry in self.open.take() {
            first.retire(entry.heard.take());
            first.retire(entry);
        }
    }
}

impl WindowHandle {
    /// Have `source` make a view of the system in the window: a web page, a map. The widget
    /// `NativeView` of `flui-widgets` does, lays the view out and leaves the hole it shows through.
    ///
    /// The view is made once a layout gives an area to the node that names itself in `stands`; from
    /// then on its size comes with the frames that show it. `heard` runs on the owner thread, in
    /// order with the input, with what becomes of it; [`NativeViewEvent::Gone`] is the last it
    /// hears.
    ///
    /// # Errors
    /// [`SubmitError::Admission`] with [`Unsupported`](AdmissionError::Unsupported) where the
    /// window can show no such view
    /// ([`WindowCapabilities::native_views`](flui_platform::WindowCapabilities::native_views)),
    /// [`SubmitError::Closed`] once it has closed.
    ///
    /// # Panics
    /// When the window opened as many views as there are identities.
    pub fn open_native_view(
        &self,
        source: NativeViewSource,
        stands: SubtreeAnchor,
        heard: impl Fn(NativeViewEvent) + 'static,
    ) -> Result<WindowNativeView, SubmitError> {
        let shared = self.open()?;
        let capability = shared.control.state().capabilities.native_views();
        if let WindowCapability::Absent(absence) = capability {
            return Err(AdmissionError::from(Unsupported::from(absence)).into());
        }
        let ids = &shared.native_views.ids;
        let entry = Rc::new(Entry {
            id: ids
                .next()
                .expect("BUG: a window opens fewer than u64::MAX native views"),
            source,
            stage: Cell::new(Stage::Opened),
            is_read: Cell::new(true),
            stands,
            heard: RefCell::new(Some(Rc::new(heard))),
        });
        shared
            .native_views
            .open
            .borrow_mut()
            .push(Rc::clone(&entry));
        Ok(WindowNativeView {
            shared: Rc::downgrade(&shared),
            entry,
        })
    }
}

impl WindowSource {
    /// Whether a native view waits for a layout to give it an area.
    #[must_use]
    pub fn awaits_native_views(&self) -> bool {
        let open = self.shared.native_views.open.borrow();
        open.iter().any(|entry| entry.stage.get() == Stage::Opened)
    }

    /// A frame laid its tree out: ask the window to make each native view that has an area now, as
    /// `size_of` answers for its node. One the window refuses is gone, and its owner hears so.
    ///
    /// # Panics
    /// With what hears of a view, once every view was asked for.
    pub fn mount_laid_out(&self, size_of: impl Fn(RenderId) -> Option<Size<f64>>) {
        let has_an_area = |size: &Size<f64>| size.is_finite() && !size.is_empty();
        let laid_out: Vec<(Rc<Entry>, Size<f64>)> = {
            let open = self.shared.native_views.open.borrow();
            let waiting = open.iter().filter(|e| e.stage.get() == Stage::Opened);
            waiting
                .filter_map(|entry| {
                    let size = size_of(entry.stands.get()?).filter(has_an_area)?;
                    Some((Rc::clone(entry), size))
                })
                .collect()
        };
        let mut first = FirstPanic::new();
        for (entry, size) in laid_out {
            // What hears that one was refused may close the window or drop another view.
            if self.shared.closed.get() || entry.stage.get() != Stage::Opened {
                continue;
            }
            entry.stage.set(Stage::Asked);
            let mount = NativeViewMount::new(entry.id, entry.source.clone(), size);
            let mount = WindowCommand::NativeView(NativeViewCommand::Mount(mount));
            if let Err(error) = self.shared.control.submit(mount) {
                first.contain(|| entry.gone(NativeViewError::Platform(error.to_string())));
            }
            first.retire(entry);
        }
        first.resume();
    }

    /// A frame published the semantics: tell the window of each native view an assistive technology
    /// no longer finds, and of each it finds again, as `is_read` answers for it.
    pub fn show_views_to_readers(&self, is_read: impl Fn(NativeViewId) -> bool) {
        let views = {
            let open = self.shared.native_views.open.borrow();
            let made = open.iter().filter(|e| e.stage.get() == Stage::Asked);
            let news = made.filter_map(|entry| {
                let now = is_read(entry.id);
                (entry.is_read.replace(now) != now).then_some((entry.id, now))
            });
            news.collect::<Vec<_>>()
        };
        for (view, does) in views {
            let show = WindowCommand::NativeView(NativeViewCommand::ShowToReaders(view, does));
            if let Err(error) = self.shared.control.submit(show) {
                tracing::debug!(%error, "the window was not told who reads its native view");
            }
        }
    }

    /// The window reported `event` of native view `id`: tell its owner. A report of one that was
    /// dropped or is gone reaches nobody.
    ///
    /// # Panics
    /// With the owner's code, once the view's own state is settled.
    pub fn native_view(&self, id: NativeViewId, event: NativeViewEvent) {
        if self.shared.closed.get() {
            return;
        }
        let entry = {
            let open = self.shared.native_views.open.borrow();
            open.iter().find(|entry| entry.id == id).cloned()
        };
        let Some(entry) = entry.filter(|entry| entry.stage.get() == Stage::Asked) else {
            return;
        };
        if let NativeViewEvent::Gone(error) = event {
            entry.gone(error);
            return;
        }
        let heard = entry.heard.borrow().clone();
        if let Some(heard) = heard {
            heard(event);
        }
    }
}
