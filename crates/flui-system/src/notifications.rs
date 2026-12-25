//! What the application tells its user outside its windows: a notification the
//! system shows and keeps in its list.
//!
//! A widget acquires [`Notifications`] through
//! `ctx.capability::<NotificationCapability>()` and posts a [`Notification`]
//! under a [`NotificationId`].
//!
//! ```no_run
//! use flui_system::notifications::{Notification, NotificationId, Notifications};
//!
//! fn message_came(notifications: &Notifications, chat: u32, from: &str, text: &str) {
//!     let id = NotificationId::try_new(format!("chat-{chat}")).expect("a valid name");
//!     let _ = notifications.post(
//!         &id,
//!         Notification::new(from, format!("myapp:///chat/{chat}"))
//!             .body(text)
//!             .button("Mark as read", format!("myapp:///chat/{chat}/read")),
//!     );
//! }
//! ```
//!
//! **A press is a link.** A notification and each of its buttons name a link
//! the application declares (`[package.metadata.flui.declares]`), and a press
//! opens it as any link the system opens the application with: in the `Router`
//! of its window while it runs, in the first window's where the press starts
//! it. A notification outlives the process that posted it, so nothing else a
//! press could carry reaches the application each time.
//!
//! On Windows the link opens the application that registered its scheme, which
//! a development build does only when `flui run --register-associations` starts
//! it: under plain `flui run` a press leads nowhere.
//!
//! On Linux the desktop calls the application by its id, at which one instance
//! answers: the application needs FLUI's `single-instance` feature, and is
//! refused with `single_instance(false)` or while it runs beside another
//! instance.
//!
//! On Android the application names `android.permission.POST_NOTIFICATIONS` in
//! `[package.metadata.flui.declares.android] permissions`; without it the
//! handle is refused with `NotDeclared`.
//!
//! On macOS the application runs from the bundle `flui build` makes; its plain
//! executable is refused with `NotDeclared`, as Apple's notification centre
//! knows an application by its bundle identifier.

use std::borrow::Cow;
use std::{fmt, rc::Rc};

use flui_platform::capability::{
    AppLinks, Capability, Completion, CompletionSource, ProviderContext, Resolver,
};
use flui_platform::{SystemFailure, Unsupported};

use crate::stored_name;

#[cfg(any(
    test,
    windows,
    target_os = "linux",
    target_os = "android",
    target_os = "macos",
    target_os = "ios"
))]
pub(crate) mod lane;

/// The notification capability: `ctx.capability::<NotificationCapability>()`
/// hands out [`Notifications`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum NotificationCapability {}

impl Capability for NotificationCapability {
    type Handle = Notifications;
    const NAME: &'static str = "notifications";
}

/// What a notification is known by: lower-case ASCII letters, digits, `.`, `_`
/// and `-`, starting with a letter or a digit, at most 64 bytes.
///
/// One posted under the name of another takes its place, in a later run of the
/// application too.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct NotificationId(Cow<'static, str>);

/// Why a text is not a [`NotificationId`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct InvalidNotificationId(&'static str);

impl NotificationId {
    /// The longest name, in bytes.
    pub const MAX_LEN: usize = stored_name::MAX_LEN;

    /// The name `name`, checked where the constant is compiled.
    ///
    /// # Panics
    ///
    /// If `name` breaks the rules on [`NotificationId`]; in a `const` that is a
    /// compile error.
    #[must_use]
    pub const fn from_static(name: &'static str) -> Self {
        if let Err(reason) = stored_name::check(name.as_bytes()) {
            panic!("{}", reason);
        }
        Self(Cow::Borrowed(name))
    }

    /// The name `name`, made at run time.
    ///
    /// # Errors
    ///
    /// The first rule `name` breaks.
    pub fn try_new(name: impl Into<String>) -> Result<Self, InvalidNotificationId> {
        let name = name.into();
        stored_name::check(name.as_bytes()).map_err(InvalidNotificationId)?;
        Ok(Self(Cow::Owned(name)))
    }

    /// The name's text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What the user is told, and the link a press on it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Notification {
    /// The line that says what happened.
    pub title: String,
    /// What there is to say beside it, on one line or several, if anything.
    pub body: Option<String>,
    /// The link of the application a press opens.
    pub link: String,
    /// The buttons it offers, in order. A system that has no room leaves out
    /// the last ones, and one without buttons leaves out them all.
    pub buttons: Vec<NotificationButton>,
}

/// A button of a [`Notification`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NotificationButton {
    /// What it says.
    pub label: String,
    /// The link of the application a press opens.
    pub link: String,
}

impl Notification {
    /// The longest title or button label, in bytes.
    pub const MAX_LINE_LEN: usize = 256;

    /// The longest body, in bytes.
    pub const MAX_BODY_LEN: usize = 1024;

    /// The longest link, in bytes.
    pub const MAX_LINK_LEN: usize = 512;

    /// The longest its texts and links are together, in bytes, a `"` counted as
    /// six, an `&` as five and `<` and `>` as four: Windows takes a
    /// notification as XML of at most 5 KiB.
    pub const MAX_LEN: usize = 4608;

    /// The most buttons.
    pub const MAX_BUTTONS: usize = 3;

    /// A notification that says `title` and opens `link` when it is pressed.
    #[must_use]
    pub fn new(title: impl Into<String>, link: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: None,
            link: link.into(),
            buttons: Vec::new(),
        }
    }

    /// Also say `body`.
    #[must_use]
    pub fn body(mut self, body: impl Into<String>) -> Self {
        self.body = Some(body.into());
        self
    }

    /// Also offer a button that says `label` and opens `link`.
    #[must_use]
    pub fn button(mut self, label: impl Into<String>, link: impl Into<String>) -> Self {
        self.buttons.push(NotificationButton {
            label: label.into(),
            link: link.into(),
        });
        self
    }

    /// Whether it can be shown as written and each press reaches the
    /// application.
    fn check(&self, links: &AppLinks) -> Result<(), MalformedNotification> {
        // No XML document holds the two noncharacters, so Windows would show
        // and open something else.
        let is_text = |text: &str| {
            !text
                .chars()
                .any(|c| c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}'))
        };
        let is_line = |text: &str| {
            !text.trim().is_empty() && text.len() <= Self::MAX_LINE_LEN && is_text(text)
        };
        let is_body =
            |text: &str| text.len() <= Self::MAX_BODY_LEN && text.split('\n').all(is_text);
        if self.buttons.len() > Self::MAX_BUTTONS {
            return Err(MalformedNotification::TooManyButtons);
        }
        if !is_line(&self.title)
            || !self.body.as_deref().is_none_or(is_body)
            || !self.buttons.iter().all(|button| is_line(&button.label))
        {
            return Err(MalformedNotification::Text);
        }
        let mut pressed =
            std::iter::once(&self.link).chain(self.buttons.iter().map(|button| &button.link));
        if !pressed
            .all(|link| link.len() <= Self::MAX_LINK_LEN && is_text(link) && links.admits(link))
        {
            return Err(MalformedNotification::Link);
        }
        if self.len() > Self::MAX_LEN {
            return Err(MalformedNotification::TooLong);
        }
        Ok(())
    }

    /// What [`MAX_LEN`](Self::MAX_LEN) bounds.
    fn len(&self) -> usize {
        let buttons = self.buttons.iter();
        [&self.title, &self.link]
            .into_iter()
            .chain(&self.body)
            .chain(buttons.flat_map(|button| [&button.label, &button.link]))
            .flat_map(|text| text.chars())
            .map(|character| match character {
                '"' => "&quot;".len(),
                '&' => "&amp;".len(),
                '<' | '>' => "&lt;".len(),
                _ => character.len_utf8(),
            })
            .sum()
    }
}

/// What is wrong with a notification that [`Notifications::post`] refuses
/// before the system is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MalformedNotification {
    /// The title or a label is blank or longer than
    /// [`Notification::MAX_LINE_LEN`], the body is longer than
    /// [`Notification::MAX_BODY_LEN`], or one of them holds a control character
    /// (a body may hold line breaks), U+FFFE or U+FFFF.
    #[error("a text of the notification cannot be shown as written")]
    Text,
    /// Its texts and links are longer together than [`Notification::MAX_LEN`].
    #[error("the notification is too long")]
    TooLong,
    /// It has more than [`Notification::MAX_BUTTONS`] buttons.
    #[error("the notification has too many buttons")]
    TooManyButtons,
    /// A link is longer than [`Notification::MAX_LINK_LEN`], holds a control
    /// character, U+FFFE or U+FFFF, or is not of a URL scheme the application declares or, on the
    /// Web, of its page's origin, so that a press on it would not reach the
    /// application.
    #[error("a link of the notification does not lead to the application")]
    Link,
}

/// Why a request about notifications was not carried out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum NotificationError {
    /// The notification is malformed, as the [`MalformedNotification`] says.
    #[error("the notification is malformed: {0}")]
    Invalid(#[from] MalformedNotification),
    /// The user does not let the application notify them, or was not asked yet
    /// ([`Notifications::ask`]).
    #[error("the user does not let the application notify them")]
    Denied,
    /// This system shows no notifications of this application; the
    /// [`Unsupported`] says why.
    #[error("the system shows no notifications of this application: {0}")]
    Unsupported(#[from] Unsupported),
    /// The system failed in a way the handle does not name.
    #[error("the system failed: {0}")]
    Failed(#[from] SystemFailure),
}

/// What the user said about the application's notifications.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NotificationPermission {
    /// They are shown: the user said yes, or the system asks nobody.
    Granted,
    /// They are not shown: the user said no or turned them off. The system's
    /// settings change that; [`Notifications::ask`] seldom does, since of the
    /// systems only Android asks once more, after a first no.
    Denied,
    /// The user was not asked; [`Notifications::ask`] asks them.
    NotAsked,
}

/// What a post or a removal answers.
pub type NotificationChange = Result<(), NotificationError>;

/// What a question about the user's permission answers.
pub type PermissionAnswer = Result<NotificationPermission, NotificationError>;

/// The system's notifications as [`Notifications`] reaches them.
///
/// Owner-local. A notification it receives is well formed and its links are
/// the application's; it answers through the [`Resolver`] once the system has
/// the request, never calling back into the handle. It carries out the
/// requests of one handle about one id in the order they came.
pub trait NotificationBackend: 'static {
    /// Show `notification` in place of the one shown under `id`.
    fn post(
        &self,
        id: NotificationId,
        notification: Notification,
        answer: Resolver<NotificationChange>,
    );
    /// Take the notification `id` down; one that is not shown is down already.
    fn withdraw(&self, id: NotificationId, answer: Resolver<NotificationChange>);
    /// What the user said, asking nobody.
    fn permission(&self, answer: Resolver<PermissionAnswer>);
    /// Ask the user, where they were not asked yet, and answer what they said.
    fn ask(&self, answer: Resolver<PermissionAnswer>);
}

/// Widget-facing notifications of the application.
///
/// Owner-thread (`!Send`), cheap to clone. An answer settles at an owner turn
/// after the system answers, never inside the call that asked. A request whose
/// [`Completion`] is dropped is carried out all the same.
#[derive(Clone)]
pub struct Notifications {
    backend: Rc<dyn NotificationBackend>,
    links: AppLinks,
    completions: CompletionSource,
}

impl Notifications {
    /// A handle over `backend` for the acquisition `ctx`.
    ///
    /// # Errors
    ///
    /// Why a press could not reach the application
    /// ([`ProviderContext::app_links`]): it declares no link of its own, or on
    /// Linux it runs several instances.
    pub fn try_new(
        backend: impl NotificationBackend,
        ctx: &ProviderContext<'_>,
    ) -> Result<Self, Unsupported> {
        let links = ctx
            .app_links()
            .map_err(Unsupported::of::<NotificationCapability>)?;
        Ok(Self {
            backend: Rc::new(backend),
            links,
            completions: ctx.completions().clone(),
        })
    }

    /// Show `notification` under `id`, in place of the one shown there.
    ///
    /// A malformed one is refused without asking the system
    /// ([`NotificationError::Invalid`]). Posting asks the user for nothing: an
    /// application calls [`ask`](Self::ask) when they can see why.
    pub fn post(
        &self,
        id: &NotificationId,
        notification: Notification,
    ) -> Completion<NotificationChange> {
        let (completion, answer) = self.completions.pending();
        match notification.check(&self.links) {
            Ok(()) => self.backend.post(id.clone(), notification, answer),
            // The owner retiring first leaves nothing waiting for the answer.
            Err(malformed) => drop(answer.resolve(Err(malformed.into()))),
        }
        completion
    }

    /// Take the notification `id` down, one an earlier run of the application
    /// posted included, but in a browser, where a page takes down only what it
    /// posted itself. One that is not shown is down already.
    pub fn withdraw(&self, id: &NotificationId) -> Completion<NotificationChange> {
        let (completion, answer) = self.completions.pending();
        self.backend.withdraw(id.clone(), answer);
        completion
    }

    /// What the user said about the application's notifications, without asking
    /// them.
    pub fn permission(&self) -> Completion<PermissionAnswer> {
        let (completion, answer) = self.completions.pending();
        self.backend.permission(answer);
        completion
    }

    /// Ask the user to let the application notify them, where the system asks
    /// and they were not asked yet; answers what they said.
    pub fn ask(&self) -> Completion<PermissionAnswer> {
        let (completion, answer) = self.completions.pending();
        self.backend.ask(answer);
        completion
    }
}

impl fmt::Debug for Notifications {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Notifications").finish_non_exhaustive()
    }
}
