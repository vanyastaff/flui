//! A window driven on the host itself, for owner code that fails or reenters: a failure reaches the
//! test as it was raised, and the page is replaced from inside a callback the window is running. A
//! step of the scenario `Tester` ends on the first and refuses the second.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Offset;
use flui_interaction::events::{PointerKind, make_down_event, make_up_event};
use flui_interaction::focus::FocusManager;
use flui_painting::Alignment;
use flui_platform::text::store::TextStore;
use flui_platform::{ImeEvent, PlatformInput};
use flui_testing::host::{HeadlessHost, HeadlessWindow};
use flui_testing::text_store_host::RecordingTextStoreHost;
use flui_view::prelude::*;
use flui_view::{BoxedView, LifecycleContext, RebuildHandle, RebuildReason};
use flui_widgets::Align;

/// The one root of the window, which shows the page of the moment.
#[derive(Clone, StatefulView)]
struct Root {
    page: Rc<RefCell<BoxedView>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
    focus: Rc<RefCell<Option<Rc<FocusManager>>>>,
}

struct WindowContent;

impl StatefulView for Root {
    type State = WindowContent;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> WindowContent {
        self.rebuild.replace(Some(ctx.rebuild_handle()));
        self.focus.replace(Some(ctx.focus_manager()));
        WindowContent
    }
}

impl ViewState<Root> for WindowContent {
    fn build(&self, view: &Root, _ctx: &dyn BuildContext) -> impl IntoView {
        view.page.borrow().clone()
    }
}

/// `view` as small as it asks to be, at the corner of the window.
fn at_the_corner(view: impl IntoView) -> BoxedView {
    Align::new(Alignment::TOP_LEFT).child(view).boxed()
}

/// An 800 by 600 window over one page.
pub(crate) struct OwnedWindow {
    pub(crate) host: HeadlessHost,
    root: Root,
}

impl OwnedWindow {
    /// `view` in a window whose input method pulls from the focused field's store.
    pub(crate) fn pulled(view: impl IntoView) -> Self {
        Self::mounted(view, HeadlessWindow::new(800, 600).with_text_store_host())
    }

    /// `view` in a window whose input method pushes its events to the focused field.
    pub(crate) fn pushed(view: impl IntoView) -> Self {
        Self::mounted(view, HeadlessWindow::new(800, 600).with_text_input())
    }

    fn mounted(view: impl IntoView, window: HeadlessWindow) -> Self {
        let root = Root {
            page: Rc::new(RefCell::new(at_the_corner(view))),
            rebuild: Rc::default(),
            focus: Rc::default(),
        };
        let host = HeadlessHost::new(window);
        host.attach(&root).expect("a fresh host has no root");
        let mut window = Self { host, root };
        window.pump();
        window
    }

    /// Runs a frame where the clock stands, raising what failed in it.
    pub(crate) fn pump(&mut self) {
        let _outcome = self.host.pump(Duration::ZERO);
    }

    /// Shows `view` in place of the page, and runs the next frame.
    pub(crate) fn replace(&mut self, view: impl IntoView) {
        self.root.page.replace(at_the_corner(view));
        self.root
            .rebuild
            .borrow()
            .as_ref()
            .expect("the root is mounted")
            .schedule(RebuildReason::StateChange);
        let wait = self.host.time_to_next_frame().unwrap_or(Duration::ZERO);
        let _outcome = self.host.pump(wait);
    }

    /// The manager of the window's focus: what a key is dispatched through.
    pub(crate) fn focus_manager(&self) -> Rc<FocusManager> {
        let focus = self.root.focus.borrow();
        Rc::clone(focus.as_ref().expect("the root is built"))
    }

    /// The mouse's primary button goes down at `(x, y)`.
    pub(crate) fn press(&self, x: f64, y: f64) {
        let event = make_down_event(Offset::new(x, y), PointerKind::Mouse).expect("a finite point");
        self.host.dispatch(PlatformInput::Pointer(event));
    }

    /// The mouse's primary button lifts at `(x, y)`.
    pub(crate) fn release(&self, x: f64, y: f64) {
        let event = make_up_event(Offset::new(x, y), PointerKind::Mouse).expect("a finite point");
        self.host.dispatch(PlatformInput::Pointer(event));
    }

    /// One event of an input method that pushes.
    pub(crate) fn ime(&self, event: ImeEvent) {
        self.host.dispatch(PlatformInput::Ime(event));
    }

    /// The input method a [`pulled`](Self::pulled) window serves.
    pub(crate) fn text_services(&self) -> &Rc<RecordingTextStoreHost> {
        self.host
            .text_store_host()
            .expect("the window's input method pulls")
    }

    /// The store of the field the input method serves now.
    pub(crate) fn store(&self) -> Option<Rc<dyn TextStore>> {
        self.text_services().focused_store()
    }
}
