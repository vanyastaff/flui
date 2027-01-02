//! An application's icon beside the clock, and the menu that opens from it
//! (ADR-0534).
//!
//! A widget or a task acquires [`StatusIcons`] through
//! `ctx.capability::<StatusIconCapability>()`, shows a [`StatusIcon`] and waits
//! for what the user chooses:
//!
//! ```no_run
//! use flui_platform::WindowIcon;
//! use flui_platform::menu::{Menu, MenuCommand, MenuEntry, MenuError};
//! use flui_system::status_icon::{
//!     StatusEvent, StatusIcon, StatusIconId, StatusIcons, StatusPicture,
//! };
//!
//! #[derive(Clone, PartialEq, Eq)]
//! enum Command {
//!     Open,
//!     Quit,
//! }
//!
//! fn icon(unread: u32, drawn: WindowIcon) -> Result<StatusIcon<Command>, MenuError> {
//!     let menu = Menu::try_new([
//!         MenuCommand::new("Open", Command::Open).default_command().into(),
//!         MenuEntry::Separator,
//!         MenuCommand::new("Quit", Command::Quit).into(),
//!     ])?;
//!     Ok(StatusIcon::new(
//!         StatusIconId::from_static("messages"),
//!         StatusPicture::stencil(drawn),
//!         format!("Messages: {unread} unread"),
//!         menu,
//!     ))
//! }
//!
//! async fn stay(icons: StatusIcons, drawn: WindowIcon) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut item = icons.show(icon(0, drawn)?)?;
//!     loop {
//!         match item.next_event().await {
//!             StatusEvent::Chosen(Command::Open) => { /* show the window */ }
//!             StatusEvent::Chosen(Command::Quit) => { /* ask to quit */ }
//!             StatusEvent::Ended(error) => return Err(error.into()),
//!             _ => {}
//!         }
//!     }
//! }
//! ```
//!
//! **Closing to the icon.** Hide the window instead of closing it once
//! [`Presence::Shown`] was the last word. Where the icon goes later, a panel that
//! ended among the reasons, and no window is shown, the host shows the one hidden
//! last, so the application stays within reach.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use flui_platform::capability::{Capability, ForwardToken, ProviderContext, WayBack};
use flui_platform::menu::{Menu, MenuChoice, MenuPicture, MenuTable};
use flui_platform::{SystemFailure, WindowIcon};
use web_time::Instant;

use crate::stored_name;

mod feed;

pub(crate) use feed::ChoiceReport;
pub use feed::StatusFeed;

/// The status icon capability: `ctx.capability::<StatusIconCapability>()` hands
/// out [`StatusIcons`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum StatusIconCapability {}

impl Capability for StatusIconCapability {
    type Handle = StatusIcons;
    const NAME: &'static str = "status-icon";
}

/// What an icon is known by among the application's: lower-case ASCII letters,
/// digits, `.`, `_` and `-`, starting with a letter or a digit, at most 64 bytes.
///
/// The desktop remembers by it where the user put the icon, so it stays the same
/// from one run to the next.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct StatusIconId(std::borrow::Cow<'static, str>);

/// Why a text is not a [`StatusIconId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidStatusIconId(&'static str);

impl StatusIconId {
    /// The longest name, in bytes.
    pub const MAX_LEN: usize = stored_name::MAX_LEN;

    /// The name `name`, checked where the constant is compiled.
    ///
    /// # Panics
    ///
    /// If `name` breaks the rules on [`StatusIconId`]; in a `const` that is a
    /// compile error.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        if let Err(reason) = stored_name::check(name.as_bytes()) {
            panic!("{}", reason);
        }
        Self(std::borrow::Cow::Borrowed(name))
    }

    /// The name `name`.
    ///
    /// # Errors
    ///
    /// [`InvalidStatusIconId`] with the rule it breaks.
    pub fn try_new(name: impl Into<String>) -> Result<Self, InvalidStatusIconId> {
        let name = name.into();
        stored_name::check(name.as_bytes()).map_err(InvalidStatusIconId)?;
        Ok(Self(std::borrow::Cow::Owned(name)))
    }

    /// The name as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// The picture of an icon, in the sizes the application drew it in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusPicture {
    icon: WindowIcon,
    is_stencil: bool,
}

impl StatusPicture {
    /// `icon` in its own colours.
    #[must_use]
    pub fn colored(icon: WindowIcon) -> Self {
        Self {
            icon,
            is_stencil: false,
        }
    }

    /// `icon` as a stencil: its transparency is the shape, and the desktop's own
    /// colour for its status area fills it, light on a dark one.
    #[must_use]
    pub fn stencil(icon: WindowIcon) -> Self {
        Self {
            icon,
            is_stencil: true,
        }
    }

    /// The drawing.
    #[must_use]
    pub fn icon(&self) -> &WindowIcon {
        &self.icon
    }

    /// Whether only its shape is the application's.
    #[must_use]
    pub fn is_stencil(&self) -> bool {
        self.is_stencil
    }
}

/// An icon beside the clock: a value, shown by [`StatusIcons::show`] and
/// changed by [`StatusItem::update`].
///
/// It has a menu always: no system tells an application of every press on its
/// icon, and each opens a menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusIcon<C> {
    id: StatusIconId,
    picture: StatusPicture,
    text: Arc<str>,
    menu: Menu<C>,
}

impl<C> StatusIcon<C> {
    /// The most characters of the text a desktop shows whole; Windows cuts what is
    /// longer.
    pub const SHOWN_TEXT: usize = 127;

    /// The icon `id` with `picture` and `menu`. `text` says what it is and what it
    /// tells now, to a pointer that rests on it and to a screen reader.
    pub fn new(
        id: StatusIconId,
        picture: StatusPicture,
        text: impl Into<Arc<str>>,
        menu: Menu<C>,
    ) -> Self {
        Self {
            id,
            picture,
            text: text.into(),
            menu,
        }
    }
}

/// What a [`StatusArea`] draws of a [`StatusIcon`]. Cheap to clone, and free of the
/// application's own type.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StatusDrawing {
    /// The icon.
    pub picture: StatusPicture,
    /// What it says.
    pub text: Arc<str>,
    /// What opens from it.
    pub menu: MenuPicture,
}

/// Where the icon is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Presence {
    /// In a status area that somebody shows.
    Shown,
    /// Nowhere: the desktop has no status area, or it ended. The icon appears by
    /// itself once there is one.
    Absent,
    /// The system took it and does not tell whether the user lets it show, as
    /// macOS does.
    Unconfirmed,
}

/// Why no icon is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum StatusError {
    /// Another [`StatusItem`] shows an icon of this name.
    #[error("an icon of this name is shown already")]
    AlreadyShown,
    /// The text is empty: a screen reader would have nothing to say.
    #[error("the icon's text is empty")]
    EmptyText,
    /// The text has a control character, a line's end among them. A session bus
    /// ends the connection of a program that sends it a zero.
    #[error("the icon's text has a control character")]
    ControlInText,
    /// The process used every id a menu entry can have.
    #[error(transparent)]
    IdsExhausted(#[from] flui_foundation::IdExhausted),
    /// The system refused it.
    #[error("the system shows no icon: {0}")]
    System(#[source] SystemFailure),
}

/// What happens to an icon.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StatusEvent<C> {
    /// Where the icon is now. The first event is one of these; of several that
    /// wait only the newest is told, ahead of the choices.
    Presence(Presence),
    /// The user chose this command, in the menu or, being the default one, by a
    /// press on the icon.
    ///
    /// The application may bring a window of its own to the front for it
    /// ([`WindowCommand::Activate`](flui_platform::WindowCommand::Activate)), once
    /// and within ten seconds.
    Chosen(C),
    /// So many choices came to nothing: more waited than
    /// [`StatusFeed::MAX_WAITING`], or the command had left the menu long ago.
    Missed(u32),
    /// The system took the icon away for good. Each later call answers it again.
    Ended(StatusError),
}

/// The system's status area as [`StatusIcons`] reaches it.
///
/// Owner-local. It tells through `feed` what happens to the icon, from any
/// thread, and never waits for the application.
pub trait StatusArea: 'static {
    /// Show `drawing` as the icon `id`, until the hold is dropped.
    ///
    /// # Errors
    ///
    /// [`StatusError`] where the system refuses it at once; what goes wrong later
    /// is told to `feed`.
    fn show(
        &self,
        id: &StatusIconId,
        drawing: StatusDrawing,
        feed: StatusFeed,
    ) -> Result<Box<dyn StatusHold>, StatusError>;
}

/// One icon in a [`StatusArea`], which goes as this is dropped.
pub trait StatusHold {
    /// Show `drawing` instead. Of several the system has not taken yet the newest
    /// is shown.
    fn update(&self, drawing: StatusDrawing);
}

/// The ids of the icons a runtime shows.
type ShownIds = Rc<RefCell<Vec<StatusIconId>>>;

/// Widget-facing status icons.
///
/// Owner-thread (`!Send`), cheap to clone.
#[derive(Clone)]
pub struct StatusIcons {
    area: Rc<dyn StatusArea>,
    shown: ShownIds,
    way_back: WayBack,
}

/// The ids shown, one list to a UI runtime.
#[derive(Default)]
struct RuntimeIds(ShownIds);

impl StatusIcons {
    /// A handle over `area` for the acquisition `ctx`.
    pub fn new(area: impl StatusArea, ctx: &ProviderContext<'_>) -> Self {
        Self {
            area: Rc::new(area),
            shown: Rc::clone(&ctx.runtime_local::<RuntimeIds>().0),
            way_back: ctx.way_back(),
        }
    }

    /// Show `icon` for as long as the item is held.
    ///
    /// # Errors
    ///
    /// [`StatusError`] where nothing is shown: an icon of its name is, its text is
    /// empty or holds a control character, or the system refuses it. A desktop without a status area is no
    /// error: the item tells [`Presence::Absent`].
    pub fn show<C: Clone + Eq>(&self, icon: StatusIcon<C>) -> Result<StatusItem<C>, StatusError> {
        let mut table = MenuTable::new();
        let drawing = draw(&mut table, &icon)?;
        let name = ShownName::take(&self.shown, &icon.id)?;
        let feed = StatusFeed::new(self.way_back.reachable());
        let hold = self.area.show(&icon.id, drawing, feed.clone())?;
        Ok(StatusItem {
            hold: Some(hold),
            feed,
            table,
            ready: VecDeque::new(),
            icon,
            way_back: self.way_back.clone(),
            _name: name,
        })
    }
}

impl fmt::Debug for StatusIcons {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatusIcons").finish_non_exhaustive()
    }
}

fn draw<C: Clone + Eq>(
    table: &mut MenuTable<C>,
    icon: &StatusIcon<C>,
) -> Result<StatusDrawing, StatusError> {
    if icon.text.trim().is_empty() {
        return Err(StatusError::EmptyText);
    }
    if icon.text.contains(char::is_control) {
        return Err(StatusError::ControlInText);
    }
    Ok(StatusDrawing {
        picture: icon.picture.clone(),
        text: Arc::clone(&icon.text),
        menu: table.draw(&icon.menu)?,
    })
}

/// The name of a shown icon, free again as it is dropped.
struct ShownName {
    shown: ShownIds,
    id: StatusIconId,
}

impl ShownName {
    fn take(shown: &ShownIds, id: &StatusIconId) -> Result<Self, StatusError> {
        let mut ids = shown.borrow_mut();
        if ids.contains(id) {
            return Err(StatusError::AlreadyShown);
        }
        ids.push(id.clone());
        Ok(Self {
            shown: Rc::clone(shown),
            id: id.clone(),
        })
    }
}

impl Drop for ShownName {
    fn drop(&mut self) {
        self.shown.borrow_mut().retain(|id| *id != self.id);
    }
}

/// An icon beside the clock, which goes as this is dropped, and what was chosen
/// and not yet heard with it.
///
/// Owner-thread (`!Send`).
#[must_use = "dropping the item takes the icon away"]
pub struct StatusItem<C> {
    /// `None` only while the item is dropped: the icon goes before its name is
    /// free.
    hold: Option<Box<dyn StatusHold>>,
    feed: StatusFeed,
    table: MenuTable<C>,
    /// The choices heard and not yet asked for, resolved by the menu they were
    /// made in.
    ready: VecDeque<PendingChoice<C>>,
    icon: StatusIcon<C>,
    way_back: WayBack,
    _name: ShownName,
}

/// A choice that waits to be asked for.
enum PendingChoice<C> {
    Chosen(C, Option<(ForwardToken, Instant)>),
    Missed(u32),
}

impl<C: Clone + Eq> StatusItem<C> {
    /// How long after a choice it still brings a window to the front.
    pub const FORWARD_FOR: Duration = Duration::from_secs(10);

    /// The icon as it was shown last.
    #[must_use]
    pub fn icon(&self) -> &StatusIcon<C> {
        &self.icon
    }

    /// Show `icon` in the place of the one before: its picture, text and menu.
    /// Does nothing where they are the same. Its id stays that of the item.
    ///
    /// # Errors
    ///
    /// [`StatusError::EmptyText`], [`StatusError::ControlInText`] and
    /// [`StatusError::IdsExhausted`]; the icon before is shown on.
    pub fn update(&mut self, mut icon: StatusIcon<C>) -> Result<(), StatusError> {
        icon.id = self.icon.id.clone();
        if icon == self.icon {
            return Ok(());
        }
        // What was chosen so far was chosen in the menu before.
        self.hear();
        let drawing = draw(&mut self.table, &icon)?;
        let before = std::mem::replace(&mut self.icon, icon);
        if let Some(hold) = &self.hold {
            hold.update(drawing);
        }
        drop(before);
        Ok(())
    }

    /// The next thing that happens to the icon.
    ///
    /// An event leaves the queue in the poll that answers with it: a future
    /// dropped before that, by `select!` among others, loses none.
    pub fn next_event(&mut self) -> impl Future<Output = StatusEvent<C>> + '_ {
        std::future::poll_fn(|cx| self.poll_next(cx))
    }

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<StatusEvent<C>> {
        // Heard after the waker is in place, so nothing told between the two is
        // slept through.
        self.feed.wake_by(cx.waker());
        self.hear();
        if let Some(presence) = self.feed.take_presence() {
            return Poll::Ready(StatusEvent::Presence(presence));
        }
        match self.ready.pop_front() {
            Some(PendingChoice::Chosen(command, right)) => {
                if let Some((token, until)) = right {
                    self.way_back.may_come_forward(token, until);
                }
                Poll::Ready(StatusEvent::Chosen(command))
            }
            Some(PendingChoice::Missed(missed)) => Poll::Ready(StatusEvent::Missed(missed)),
            None => self.feed.ended().map_or(Poll::Pending, |error| {
                Poll::Ready(StatusEvent::Ended(error))
            }),
        }
    }

    /// Turn what the system told so far into the application's commands.
    fn hear(&mut self) {
        let (choice_reports, open) = self.feed.take();
        for choice_report in choice_reports {
            let heard = match choice_report {
                ChoiceReport::Chosen {
                    id,
                    token,
                    at,
                    open,
                } => {
                    self.set_open(open.as_ref());
                    match self.table.choice(id) {
                        MenuChoice::Command(command) => PendingChoice::Chosen(
                            command,
                            token.map(|token| (token, at + Self::FORWARD_FOR)),
                        ),
                        MenuChoice::Forgotten => PendingChoice::Missed(1),
                        MenuChoice::Nothing => continue,
                    }
                }
                ChoiceReport::Missed(missed) => PendingChoice::Missed(missed),
            };
            // An application that changes its icon again and again and never asks
            // hears how many it missed.
            let more = match heard {
                PendingChoice::Missed(more) => more,
                PendingChoice::Chosen(..) if self.ready.len() < StatusFeed::MAX_WAITING => {
                    self.ready.push_back(heard);
                    continue;
                }
                PendingChoice::Chosen(..) => 1,
            };
            if let Some(PendingChoice::Missed(missed)) = self.ready.back_mut() {
                *missed = missed.saturating_add(more);
            } else {
                self.ready.push_back(PendingChoice::Missed(more));
            }
        }
        // After the choices: what a menu that closed since showed is known until
        // here.
        self.set_open(open.as_ref());
    }

    /// The menu shows `picture`, or is closed.
    fn set_open(&mut self, picture: Option<&MenuPicture>) {
        match picture {
            Some(picture) => self.table.opened(picture),
            None => self.table.closed(),
        }
    }
}

impl<C> Drop for StatusItem<C> {
    fn drop(&mut self) {
        drop(self.hold.take());
        self.feed.close();
    }
}

impl<C> fmt::Debug for StatusItem<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StatusItem")
            .field("id", &self.icon.id)
            .finish_non_exhaustive()
    }
}
