//! A popup of a window, owned by what shows it (ADR-0536 §9).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::{Point, Rect, Size, Vec2};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{IdMint, PopupId, PressId};
use flui_platform::popup::{
    PlacementSide, PopupArea, PopupCommand, PopupDismissal, PopupEvent, PopupGeneration, PopupPage,
    PopupShow,
};
use flui_platform::{
    AdmissionError, SubmitError, Unsupported, WindowCapability, WindowCommand, WindowExtent,
    WindowMode, WindowPosition, WindowState,
};

use super::{Shared, WindowHandle, WindowSource};

/// Why a window was not asked to show a popup ([`WindowPopup::show`]).
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum ShowPopupError {
    /// The popup was taken away: it is shown no more, and a new one is opened
    /// in its place.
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

    /// As the popup that `press` opened: where the window system grants it, the popup takes the
    /// pointer and the keyboard under that press. A popup shown again after its page had no area is
    /// opened by none.
    pub fn opened_by(self, press: PressId) -> Self {
        self.entry.opened_by.set(Some(press));
        self
    }

    /// As a popup of `parent`, as a submenu is of its menu: it is shown once the parent is, and
    /// leaves the screen before it, however the parent goes. One that goes because its parent was
    /// taken away tells its owner so; dropping the parent takes it away with no word, since whoever
    /// drops a menu drops its submenus.
    ///
    /// # Panics
    /// If `parent` was not opened before this popup: a popup stands on an older one, so that no
    /// chain of them comes back to itself.
    pub fn child_of(self, parent: PopupId) -> Self {
        assert!(
            parent < self.entry.id,
            "a popup stands on one opened before it"
        );
        self.entry.parent.set(Some(parent));
        self
    }

    /// Ask the window to show `page`, or to move and resize the popup to it.
    /// Each request is newer than the last, and a report that answers an older
    /// one is not heard.
    ///
    /// # Errors
    /// [`ShowPopupError::Dismissed`] once the popup was taken away;
    /// [`ShowPopupError::Submit`] with what the window refuses, the popup then
    /// standing as it was asked for last.
    pub fn show(&self, page: PopupPage) -> Result<(), ShowPopupError> {
        let shared = self.shared.upgrade().filter(|shared| !shared.closed.get());
        match shared {
            Some(shared) => {
                let state = shared.control.state();
                shared.show_popup(&self.entry, page, &state)
            }
            None if self.entry.stage.get() == Stage::Dismissed => Err(ShowPopupError::Dismissed),
            None => Err(SubmitError::Closed.into()),
        }
    }

    /// Where the window system put the popup last, where it is the one to place it. `None` before
    /// its first answer.
    #[must_use]
    pub fn placed(&self) -> Option<PopupPlace> {
        self.entry.placed.get()
    }

    /// Layout placed the popup's page: `page` in the coordinates of whatever
    /// lays it out, with its corner and the size it took. A page that takes less than it asked for
    /// because the window system gave it no more ([`placed`](Self::placed)) is asked for at the
    /// same size still, until its content changes.
    /// The window is asked to show it once the
    /// frame's layout is done, where the tree then puts the page, and again
    /// only as what it is asked for changes. A page with no area is shown nowhere: the
    /// popup leaves the screen until one that has some. For a layout to call: it runs no code
    /// it does not own.
    pub fn follow_layout(&self, page: PopupPage) {
        self.entry.laid_out.replace(Some(page));
    }
}

impl Drop for WindowPopup {
    fn drop(&mut self) {
        // Whatever still walks the popups neither shows nor tells this one.
        let before = self.entry.stage.replace(Stage::Dismissed);
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        shared.popups.forget(self.entry.id);
        if !shared.closed.get() {
            for child in shared.popups.opened_from(self.entry.id) {
                if let Stage::Asked(_) = child.stage.replace(Stage::Dismissed) {
                    shared.close_popup(child.id);
                }
            }
            if matches!(before, Stage::Asked(_)) {
                shared.close_popup(self.entry.id);
            }
        }
    }
}

/// Where the window system put a popup, and what it answered with that
/// ([`WindowPopup::placed`]).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PopupPlace {
    /// The popup's rectangle in the window, in logical pixels.
    pub rect: Rect,
    /// The side of its anchor it is on.
    pub side: PlacementSide,
    /// The size the window was asked for.
    pub asked: Size,
}

impl PopupPlace {
    /// How much smaller than what was asked for a rectangle may be and still hold it: a window
    /// system counts in whole pixels.
    const ROUNDING: f64 = 1.0;

    /// Whether the rectangle has less width, and less height, than was asked for.
    fn cuts(&self) -> (bool, bool) {
        let cut = |asked: f64, given: f64| asked - given >= Self::ROUNDING;
        (
            cut(self.asked.width, self.rect.width()),
            cut(self.asked.height, self.rect.height()),
        )
    }

    /// The most the page may take of `limit`: what the popup was given, where that is less than
    /// was asked for.
    #[must_use]
    pub fn limit(&self, limit: Size) -> Size {
        let (width, height) = self.cuts();
        let bound = |cut: bool, given: f64, limit: f64| if cut { given.min(limit) } else { limit };
        Size::new(
            bound(width, self.rect.width(), limit.width),
            bound(height, self.rect.height(), limit.height),
        )
    }

    /// The size to ask for on `output` of a page that takes `taken`, and took `first` in the frame
    /// after it was put here. While a page that was cut keeps that size, its content is the one
    /// that was asked for, whose size it has no room to show; any other size is its new one.
    fn wanted(&self, taken: Size, first: Size, output: Size) -> Size {
        let (width, height) = self.cuts();
        let mut wanted = taken;
        if width && taken.width == first.width {
            wanted.width = self.asked.width.min(output.width);
        }
        if height && taken.height == first.height {
            wanted.height = self.asked.height.min(output.height);
        }
        wanted
    }
}

/// Where a popup stands with its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// The window was not asked to show it yet.
    Opened,
    /// The window was asked last by this request.
    Asked(PopupGeneration),
    /// Its page has no area, so it was closed after this request.
    Emptied(PopupGeneration),
    /// It was taken away, or dropped.
    Dismissed,
}

type Listener = Rc<dyn Fn(PopupEvent)>;

struct Entry {
    id: PopupId,
    /// The press that opened it ([`WindowPopup::opened_by`]).
    opened_by: Cell<Option<PressId>>,
    /// The popup it belongs to ([`WindowPopup::child_of`]).
    parent: Cell<Option<PopupId>>,
    stage: Cell<Stage>,
    /// The page as layout placed it last, in the coordinates of what lays it
    /// out.
    laid_out: RefCell<Option<PopupPage>>,
    /// The size the window was asked for last.
    asked: Cell<Option<WindowExtent>>,
    /// The window system's last answer.
    placed: Cell<Option<PopupPlace>>,
    /// The size the page took in the first frame after that answer. The size of a later frame that
    /// differs is a change of the page's content. It is read once a frame, since a page that builds
    /// for its room takes another size in the passes of one layout.
    taken: Cell<Option<Size>>,
    /// The page the frames' layout asked the window for last, in the window.
    followed: RefCell<Option<PopupPage>>,
    /// How the window stood as it was asked last.
    window: RefCell<Option<Standing>>,
    /// The owner's code, run and dropped with no borrow held. It goes with the
    /// last report it can hear, a dismissal or the window's close, so that an
    /// owner it holds, which holds the popup, is let go of.
    heard: RefCell<Option<Listener>>,
}

/// What of a window its popups stand by: one that changes takes them away,
/// since not every window system moves them along (ADR-0536 §9).
#[derive(Debug, Clone, PartialEq)]
struct Standing {
    position: Option<WindowPosition>,
    size: WindowExtent,
    on_screen: bool,
    area: PopupArea,
    /// The page's rectangle in the window, where the frame placed it.
    page: Option<Rect>,
}

impl Standing {
    fn of(state: &WindowState, page: &PopupPage) -> Self {
        Self {
            position: state.outer.position(),
            size: state.content_size,
            on_screen: on_screen(state),
            area: state.popup_area.clone(),
            page: page.at.map(|at| {
                let size = page.size.get();
                Rect::from_ltwh(at.x, at.y, size.width, size.height)
            }),
        }
    }

    /// Whether a popup asked for as the window stood this way stays in `state`.
    fn holds_in(&self, state: &WindowState) -> bool {
        self.size == state.content_size
            && on_screen(state) == self.on_screen
            && !self.moved_to(state)
            && self.has_its_monitor_in(&state.popup_area)
    }

    fn moved_to(&self, state: &WindowState) -> bool {
        let (before, now) = (self.position, state.outer.position());
        match before.zip(now) {
            Some((before, now)) if before.display() == now.display() => before != now,
            // A position is measured on its display, and a window may learn it
            // late: where the monitors stay as they were around the window, it
            // did not move.
            _ => before != now && self.area != state.popup_area,
        }
    }

    /// The window went on to `state`, in which the popup stays: what it stands
    /// by next is where the window is now, last known where `state` does not
    /// say.
    fn went_on_to(&mut self, state: &WindowState) {
        self.position = state.outer.position().or(self.position);
        self.area.clone_from(&state.popup_area);
    }

    fn has_its_monitor_in(&self, area: &PopupArea) -> bool {
        match (self.page, area) {
            (Some(page), PopupArea::Screen(monitors)) => {
                monitors.areas().iter().any(|area| area.overlaps(&page))
            }
            (_, PopupArea::Inside) => self.area == PopupArea::Inside,
            _ => true,
        }
    }
}

/// Whether a page can be laid out at `rect`.
fn has_area(rect: Rect) -> bool {
    let (width, height) = (rect.width(), rect.height());
    let at = [rect.left(), rect.top(), width, height];
    at.into_iter().all(f64::is_finite) && width > 0.0 && height > 0.0
}

/// Whether the window can have a popup on the screen: one that is hidden or
/// minimized shows none.
fn on_screen(state: &WindowState) -> bool {
    state.visible && state.mode != WindowMode::Minimized
}

/// The popups of a window that are open.
#[derive(Default)]
pub(super) struct Popups {
    ids: IdMint<PopupId>,
    open: RefCell<Vec<Rc<Entry>>>,
    /// The popups a published state took away, until what shows them hears.
    displaced: RefCell<Vec<Rc<Entry>>>,
}

impl Popups {
    fn find(&self, id: PopupId) -> Option<Rc<Entry>> {
        let open = self.open.borrow();
        open.iter().find(|entry| entry.id == id).cloned()
    }

    /// The popups that stand on popup `id`, those on them too, the last opened first: the order
    /// they leave the screen in.
    fn opened_from(&self, id: PopupId) -> Vec<Rc<Entry>> {
        let open = self.open.borrow();
        let mut standing = vec![id];
        let mut children = Vec::new();
        // They stand in the order they were opened in, a popup after the one it stands on.
        for entry in open.iter() {
            if entry.parent.get().is_some_and(|on| standing.contains(&on)) {
                standing.push(entry.id);
                children.push(Rc::clone(entry));
            }
        }
        children.reverse();
        children
    }

    fn forget(&self, id: PopupId) {
        let mut open = self.open.borrow_mut();
        let at = open.iter().position(|entry| entry.id == id);
        let forgotten = at.map(|at| open.remove(at));
        drop(open);
        drop(forgotten);
    }

    /// `state` was published: the next [`Shared::take_displaced_popups`] takes
    /// away the popups that stood by another.
    pub(super) fn published(&self, state: &WindowState) {
        let open = self.open.borrow();
        let mut displaced = self.displaced.borrow_mut();
        for entry in open.iter() {
            let mut window = entry.window.borrow_mut();
            let Some(window) = window.as_mut() else {
                continue;
            };
            if window.holds_in(state) {
                window.went_on_to(state);
            } else {
                displaced.push(Rc::clone(entry));
            }
        }
    }

    /// The window closed: let go of what would hear of its popups, every one
    /// though dropping one fails.
    pub(super) fn release(&self, first: &mut FirstPanic) {
        let displaced = self.displaced.take();
        for entry in self.open.take().into_iter().chain(displaced) {
            let heard = entry.heard.take();
            first.contain(|| drop(heard));
            first.contain(|| drop(entry));
        }
    }
}

impl Shared {
    fn show_popup(
        &self,
        entry: &Entry,
        page: PopupPage,
        state: &WindowState,
    ) -> Result<(), ShowPopupError> {
        let before = entry.stage.get();
        let generation = match before {
            Stage::Opened => PopupGeneration::FIRST,
            Stage::Asked(last) | Stage::Emptied(last) => last.next(),
            Stage::Dismissed => return Err(ShowPopupError::Dismissed),
        };
        let standing = Standing::of(state, &page);
        let mut show = PopupShow::new(entry.id, page).generation(generation);
        show.opened_by = entry.opened_by.get();
        show.parent = entry.parent.get();
        // Before the window is asked: it may answer inside the call.
        entry.stage.set(Stage::Asked(generation));
        let asked_before = entry.asked.replace(Some(show.page.size));
        self.control
            .submit(WindowCommand::Popup(PopupCommand::Show(Box::new(show))))
            .inspect_err(|_| {
                // Unless the popup was taken away inside the call.
                if entry.stage.get() == Stage::Asked(generation) {
                    entry.stage.set(before);
                    entry.asked.set(asked_before);
                }
            })?;
        // Unless the window took the popup away, or was asked again, inside the call.
        if entry.stage.get() == Stage::Asked(generation) {
            entry.window.replace(Some(standing));
        }
        Ok(())
    }

    /// Ask the window to close popup `id`, and whether it took the request.
    fn close_popup(&self, id: PopupId) -> bool {
        let close = WindowCommand::Popup(PopupCommand::Close(id));
        let asked = self.control.submit(close);
        if let Err(error) = &asked {
            tracing::debug!(%error, "the window was not asked to close its popup");
        }
        asked.is_ok()
    }

    /// Take the popup away, once, and tell what shows it, though asking the
    /// window to close it fails.
    fn dismiss_popup(&self, entry: &Entry, dismissal: PopupDismissal) {
        let before = entry.stage.replace(Stage::Dismissed);
        if before == Stage::Dismissed {
            return;
        }
        let heard = entry.heard.take();
        let mut first = FirstPanic::new();
        // Those on it go before it, and hear of it before its owner does.
        for child in self.popups.opened_from(entry.id) {
            first.contain(|| self.dismiss_popup(&child, dismissal));
        }
        if matches!(before, Stage::Asked(_)) {
            // A request the window has not carried out yet would open the
            // popup again.
            first.contain(|| self.close_popup(entry.id));
        }
        first.contain(|| {
            if let Some(heard) = heard {
                heard(PopupEvent::Dismissed(dismissal));
            }
        });
        first.resume();
    }

    /// Ask the window for `entry`'s page as the last layout placed it, its
    /// corner at `corner` of the window and that of the page it stands on at `parent`, unless it
    /// was asked for that already.
    fn follow_popup(
        &self,
        entry: &Entry,
        corner: Point<f64>,
        parent: Point<f64>,
        state: &WindowState,
    ) {
        let laid_out = entry.laid_out.borrow().clone();
        let Some(mut page) = laid_out else {
            return;
        };
        let size = page.size.get();
        if size.width <= 0.0 || size.height <= 0.0 {
            // Whatever comes back is not the content that was cut.
            entry.taken.set(entry.taken.get().or(Some(size)));
            // One that is still to be closed is closed after the next layout.
            if self.empty_popup(entry) {
                entry.followed.replace(None);
            }
            return;
        }
        if let (PopupArea::Compositor { output }, Some(place)) =
            (&state.popup_area, entry.placed.get())
        {
            let first = entry.taken.get().unwrap_or(size);
            entry.taken.set(Some(first));
            let wanted = place.wanted(size, first, output.get());
            page.size = WindowExtent::try_new(wanted).unwrap_or(page.size);
        }
        let moved = page.at.map_or(Vec2::ZERO, |at| corner - at);
        page.anchor = page.anchor.translate(moved + (Point::ZERO - parent));
        // Where the window system places the popup, the place it chose is no part of the request.
        page.at = matches!(state.popup_area, PopupArea::Screen(_)).then_some(corner);
        if entry.followed.borrow().as_ref() == Some(&page) {
            return;
        }
        match self.show_popup(entry, page.clone(), state) {
            Ok(()) => {
                entry.followed.replace(Some(page));
            }
            Err(ShowPopupError::Dismissed) => {}
            Err(ShowPopupError::Submit(error)) => {
                let mut first = FirstPanic::new();
                first.contain(|| {
                    tracing::debug!(%error, "the window refused to show its popup");
                });
                first.contain(|| self.dismiss_popup(entry, PopupDismissal::System));
                first.resume();
            }
        }
    }

    /// The popup's page has no area: close it, and keep it to be shown again.
    /// `false`, and a popup that is still to be closed, where the window did not
    /// take the request.
    fn empty_popup(&self, entry: &Entry) -> bool {
        let Stage::Asked(last) = entry.stage.get() else {
            return true;
        };
        // Before the window is asked: it may answer inside the call.
        entry.stage.set(Stage::Emptied(last));
        let mut first = FirstPanic::new();
        for child in self.popups.opened_from(entry.id) {
            first.contain(|| self.dismiss_popup(&child, PopupDismissal::System));
        }
        let closed = first.contain(|| self.close_popup(entry.id)) == Some(true);
        // Unless what ran inside the call showed the popup again or took it away.
        if entry.stage.get() == Stage::Emptied(last) {
            if closed {
                entry.window.replace(None);
                // The press opened the popup that went, not the one a later page has.
                entry.opened_by.set(None);
            } else {
                entry.stage.set(Stage::Asked(last));
            }
        }
        first.resume();
        closed
    }

    /// Take away the popups the last published states displaced, every one
    /// though what shows one fails to hear. None is told once the window closed.
    pub(super) fn take_displaced_popups(&self, first: &mut FirstPanic) {
        for entry in self.popups.displaced.take() {
            first.contain(|| {
                // What hears of one may close the window.
                if !self.closed.get() {
                    self.dismiss_popup(&entry, PopupDismissal::WindowChanged);
                }
            });
        }
    }
}

impl WindowHandle {
    /// Open a popup of the window, shown from its first
    /// [`show`](WindowPopup::show) until the returned value is dropped.
    /// `heard` runs on the owner thread with what becomes of it: where the
    /// window system placed the newest request, and, once and last, that it
    /// was taken away: by the window system, because the user pressed in another
    /// window of the application, or because the window moved, was
    /// resized or left the screen
    /// ([`PopupDismissal::WindowChanged`]).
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
            opened_by: Cell::default(),
            parent: Cell::default(),
            stage: Cell::new(Stage::Opened),
            laid_out: RefCell::default(),
            asked: Cell::default(),
            placed: Cell::default(),
            taken: Cell::default(),
            followed: RefCell::default(),
            window: RefCell::default(),
            heard: RefCell::new(Some(Rc::new(heard))),
        });
        shared.popups.open.borrow_mut().push(Rc::clone(&entry));
        Ok(WindowPopup {
            shared: Rc::downgrade(&shared),
            entry,
        })
    }
}

impl WindowSource {
    /// Whether a popup of the window is open.
    #[must_use]
    pub fn has_popups(&self) -> bool {
        !self.shared.popups.open.borrow().is_empty()
    }

    /// A frame laid its tree out: ask the window to show each popup whose page
    /// was laid out ([`WindowPopup::follow_layout`]) or stands elsewhere since it was
    /// asked last. `corner` answers the window point the tree puts the page's
    /// corner at, and `None` for a page the tree does not hold. Nothing is
    /// asked while the window is hidden or minimized, which keeps no request:
    /// the frame that finds it on the screen again asks. A popup the window
    /// refuses is taken away, and what shows it hears that it was.
    ///
    /// # Panics
    /// With what shows a popup, once every popup was asked for.
    pub fn show_laid_out(&self, corner: impl Fn(PopupId) -> Option<Point<f64>>) {
        let open = self.shared.popups.open.borrow().clone();
        if open.is_empty() || self.shared.closed.get() {
            return;
        }
        let state = self.shared.control.state();
        if !on_screen(&state) {
            return;
        }
        let mut first = FirstPanic::new();
        for entry in open {
            // What hears that one was refused may close the window.
            if self.shared.closed.get() {
                break;
            }
            // One whose parent has no page, or is not on its way to the screen, waits for it.
            let parent = match entry.parent.get() {
                Some(parent) => (self.shared.popups.find(parent))
                    .filter(|parent| matches!(parent.stage.get(), Stage::Asked(_)))
                    .and_then(|parent| corner(parent.id)),
                None => Some(Point::ZERO),
            };
            if let Some((corner, parent)) = corner(entry.id).zip(parent) {
                first.contain(|| self.shared.follow_popup(&entry, corner, parent, &state));
            }
        }
        first.resume();
    }

    /// The popups that are open, the last opened first. Allocates nothing where
    /// none is.
    #[must_use]
    pub fn open_popups(&self) -> Vec<PopupId> {
        let open = self.shared.popups.open.borrow();
        let standing = open.iter().rev();
        standing
            .filter(|entry| entry.stage.get() != Stage::Dismissed)
            .map(|entry| entry.id)
            .collect()
    }

    /// Take popup `id` away, whether the window shows it yet or not, and tell
    /// its owner. Nothing for one closed or dismissed since.
    ///
    /// # Panics
    /// With the owner's code, once the popup's own state is settled.
    pub fn dismiss_popup(&self, id: PopupId, dismissal: PopupDismissal) {
        if let Some(entry) = self.shared.popups.find(id) {
            self.shared.dismiss_popup(&entry, dismissal);
        }
    }

    /// The window reported `event` of popup `id`: tell the popup's owner. A
    /// report of a popup closed or dismissed since, and a placement that
    /// answers a request older than the last or that gives the page no area, reach nobody.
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
            PopupEvent::Placed {
                generation, rect, ..
            } if generation != last || !has_area(rect) => {}
            PopupEvent::Dismissed(dismissal) => self.shared.dismiss_popup(&entry, dismissal),
            _ => {
                if let PopupEvent::Placed { rect, side, .. } = event {
                    let asked = entry.asked.get().map_or(rect.size(), WindowExtent::get);
                    entry.placed.set(Some(PopupPlace { rect, side, asked }));
                    entry.taken.set(None);
                }
                let heard = entry.heard.borrow().clone();
                if let Some(heard) = heard {
                    heard(event);
                }
            }
        }
    }
}
