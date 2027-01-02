//! What the icons' thread does with the icons, over the shell as a trait.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use flui_platform::menu::{MenuEntryId, MenuPicture};

use super::wanted::{IconNumber, WantedIcons};
use crate::status_icon::{Presence, StatusDrawing, StatusFeed, StatusPicture};

/// The shell as the icons' thread reaches it.
///
/// No call hands out a message of the thread's queue but
/// [`choose`](Self::choose).
pub(super) trait Shell {
    /// A picture as the shell takes it.
    type Image;

    /// How an icon is drawn now.
    fn look(&self) -> Look;

    /// `picture` in `look`; the failure is the Win32 error.
    fn image(&self, picture: &StatusPicture, look: Look) -> Result<Self::Image, i32>;

    /// Put the icon on the status area, or take over the one of its number.
    fn add(&self, icon: IconNumber, image: &Self::Image, text: &str) -> bool;

    /// Change an icon that is there.
    fn change(&self, icon: IconNumber, image: &Self::Image, text: &str) -> bool;

    fn remove(&self, icon: IconNumber);

    /// Open `menu` beside the icon, at a point of the screen, and answer what was
    /// chosen. Runs the thread's messages until the menu closed.
    fn choose(
        &self,
        icon: IconNumber,
        at: Point,
        menu: &MenuPicture,
    ) -> Result<Option<MenuEntryId>, i32>;

    /// Close the menu that [`choose`](Self::choose) shows.
    fn close_menu(&self);

    /// Take the foreground, which the process then holds.
    fn come_forward(&self);

    /// Within which two presses are one.
    fn double_press(&self) -> Duration;

    /// Call [`Shelf::try_again`] after `wait`, once.
    fn try_again_in(&self, wait: Duration);
}

/// A point of the screen, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Point {
    pub(super) x: i32,
    pub(super) y: i32,
}

/// How an icon is drawn on the taskbar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Look {
    /// Its width and height, in pixels.
    pub(super) side: u16,
    /// What fills a stencil: red, green, blue.
    pub(super) ink: [u8; 3],
}

/// Whether the icons' thread goes on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub(super) enum Next {
    Listen,
    End,
}

/// An icon this thread shows.
struct ShownIcon {
    revision: u64,
    drawing: StatusDrawing,
    feed: StatusFeed,
    /// Where it is, as the application was told; `None` before that.
    presence: Option<Presence>,
}

/// The icons of the application on the status area.
///
/// Every call comes from a message of the thread's queue. One may come while
/// [`choose`](Shell::choose) runs inside another, so nothing is borrowed across a
/// call of the shell or of a feed, which wakes the application's code.
pub(super) struct Shelf<S, W: Send> {
    shell: S,
    wanted_icons: Arc<WantedIcons<W>>,
    shown_icons: RefCell<BTreeMap<IconNumber, ShownIcon>>,
    look: Cell<Look>,
    /// The icon whose menu is open.
    open: Cell<Option<IconNumber>>,
    /// The menu to open once that one closed.
    next: Cell<Option<(IconNumber, Point)>>,
    /// The last press that counted.
    pressed: Cell<Option<(IconNumber, Instant)>>,
    /// How long the next wait is before an icon the shell refused is tried again.
    wait: Cell<Duration>,
    is_waiting: Cell<bool>,
}

/// The first wait for a shell that takes no icon, doubled up to [`LAST_WAIT`]. A
/// shell that starts tells so; one that is there and busy, as while the user signs
/// in, does not.
const FIRST_WAIT: Duration = Duration::from_secs(1);

/// The wait after which only a shell that starts is waited for.
const LAST_WAIT: Duration = Duration::from_secs(32);

impl<S: Shell, W: Copy + Send> Shelf<S, W> {
    pub(super) fn new(shell: S, wanted_icons: Arc<WantedIcons<W>>) -> Self {
        let look = Cell::new(shell.look());
        Self {
            shell,
            wanted_icons,
            shown_icons: RefCell::default(),
            look,
            open: Cell::new(None),
            next: Cell::new(None),
            pressed: Cell::new(None),
            wait: Cell::new(FIRST_WAIT),
            is_waiting: Cell::new(false),
        }
    }

    pub(super) fn shell(&self) -> &S {
        &self.shell
    }

    /// Show what the application wants.
    pub(super) fn follow(&self) -> Next {
        let shown = (self.shown_icons.borrow().iter())
            .map(|(number, shown_icon)| (*number, shown_icon.revision))
            .collect();
        let difference = self.wanted_icons.differs_from(&shown);
        for number in difference.gone {
            let before = self.shown_icons.borrow_mut().remove(&number);
            drop(before);
            self.shell.remove(number);
            if self.open.get() == Some(number) {
                self.shell.close_menu();
            }
        }
        for (number, icon) in difference.drawn {
            let feed = icon.feed.clone();
            let (before, was_there) = {
                let mut shown_icons = self.shown_icons.borrow_mut();
                let before = shown_icons.remove(&number);
                // An icon shown under the number of one just taken away is on the
                // area already, and hears where it is for the first time.
                let was_there = before.as_ref().is_some_and(ShownIcon::is_there);
                let presence = (before.as_ref())
                    .filter(|before| before.feed.is_same(&icon.feed))
                    .and_then(|before| before.presence);
                let now = ShownIcon {
                    revision: icon.revision,
                    drawing: icon.drawing,
                    feed: icon.feed,
                    presence,
                };
                shown_icons.insert(number, now);
                (before, was_there)
            };
            // The menu of an icon taken away is not the new one's.
            let is_new = (before.as_ref()).is_some_and(|before| !before.feed.is_same(&feed));
            drop(before);
            if is_new && self.open.get() == Some(number) {
                self.shell.close_menu();
            }
            self.draw(number, was_there);
        }
        if difference.is_over {
            Next::End
        } else {
            Next::Listen
        }
    }

    /// The shell started, or built its status area again: the icons are not on it.
    pub(super) fn area_began(&self) {
        self.wait.set(FIRST_WAIT);
        self.look.set(self.shell.look());
        for number in self.numbers() {
            self.draw(number, false);
        }
    }

    /// The user changed the colours, the contrast or the scale.
    pub(super) fn look_changed(&self) {
        let look = self.shell.look();
        if self.look.replace(look) == look {
            return;
        }
        for number in self.numbers() {
            self.draw(number, true);
        }
    }

    /// The wait the shell was asked for is over.
    pub(super) fn try_again(&self) {
        self.is_waiting.set(false);
        for number in self.numbers() {
            let is_there =
                (self.shown_icons.borrow().get(&number)).is_some_and(ShownIcon::is_there);
            if !is_there {
                self.draw(number, false);
            }
        }
    }

    /// The user pressed the icon, with the mouse or by the keyboard.
    pub(super) fn pressed(&self, number: IconNumber, at: Point, now: Instant) {
        // Windows tells a press by Enter twice, and the second of a double click.
        let is_second = (self.pressed.get()).is_some_and(|(before, when)| {
            before == number && now.saturating_duration_since(when) < self.shell.double_press()
        });
        if is_second {
            return;
        }
        self.pressed.set(Some((number, now)));
        let default = self.shown_icons.borrow().get(&number).map(|shown_icon| {
            let command = shown_icon.drawing.menu.default_command();
            (command, shown_icon.feed.clone())
        });
        match default {
            Some((Some(command), feed)) => {
                self.shell.come_forward();
                feed.chosen(command, None);
            }
            Some((None, _)) => self.menu_asked(number, at),
            None => {}
        }
    }

    /// The user asked for the icon's menu.
    pub(super) fn menu_asked(&self, number: IconNumber, at: Point) {
        if self.open.get().is_some() {
            self.next.set(Some((number, at)));
            self.shell.close_menu();
            return;
        }
        let mut asked = Some((number, at));
        while let Some((number, at)) = asked {
            self.open_menu(number, at);
            asked = self.next.take();
        }
    }

    fn open_menu(&self, number: IconNumber, at: Point) {
        let drawn = (self.shown_icons.borrow().get(&number))
            .map(|shown_icon| (shown_icon.drawing.menu.clone(), shown_icon.feed.clone()));
        let Some((menu, feed)) = drawn else {
            return;
        };
        let _open = Open::begin(&self.open, number, &feed, &menu);
        match self.shell.choose(number, at, &menu) {
            Ok(Some(id)) => feed.chosen(id, None),
            Ok(None) => {}
            Err(code) => tracing::warn!(code, "the menu of a status icon did not open"),
        }
    }

    fn numbers(&self) -> Vec<IconNumber> {
        self.shown_icons.borrow().keys().copied().collect()
    }

    /// Draw the icon `number` as it is shown now, and tell the application where it
    /// is once that changed.
    fn draw(&self, number: IconNumber, is_there: bool) {
        let drawn = (self.shown_icons.borrow().get(&number)).map(|shown_icon| {
            (
                shown_icon.drawing.picture.clone(),
                Arc::clone(&shown_icon.drawing.text),
            )
        });
        let Some((picture, text)) = drawn else {
            return;
        };
        let is_there = match self.shell.image(&picture, self.look.get()) {
            Ok(image) => {
                (is_there && self.shell.change(number, &image, &text))
                    || self.shell.add(number, &image, &text)
            }
            Err(code) => {
                tracing::warn!(code, "a status icon was not drawn");
                is_there
            }
        };
        let presence = if is_there {
            Presence::Shown
        } else {
            Presence::Absent
        };
        let feed = (self.shown_icons.borrow_mut().get_mut(&number)).and_then(|shown_icon| {
            let before = shown_icon.presence.replace(presence);
            (before != Some(presence)).then(|| shown_icon.feed.clone())
        });
        if is_there {
            self.wait.set(FIRST_WAIT);
        } else {
            self.wait_for_shell();
        }
        if let Some(feed) = feed {
            feed.presence(presence);
        }
    }

    fn wait_for_shell(&self) {
        let wait = self.wait.get();
        if wait > LAST_WAIT || self.is_waiting.replace(true) {
            return;
        }
        self.wait.set(wait * 2);
        self.shell.try_again_in(wait);
    }
}

impl ShownIcon {
    fn is_there(&self) -> bool {
        self.presence == Some(Presence::Shown)
    }
}

/// A menu is open; closed as this is dropped, a panic of what a feed wakes
/// included.
struct Open<'a> {
    icon: &'a Cell<Option<IconNumber>>,
    feed: &'a StatusFeed,
}

impl<'a> Open<'a> {
    fn begin(
        icon: &'a Cell<Option<IconNumber>>,
        number: IconNumber,
        feed: &'a StatusFeed,
        menu: &MenuPicture,
    ) -> Self {
        icon.set(Some(number));
        feed.opened(menu.clone());
        Self { icon, feed }
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.icon.set(None);
        self.feed.closed();
    }
}
