//! What the user can start from the application's icon: the tasks of its button on
//! the Windows taskbar, the entries of its Dock menu, and what a long press on its
//! icon offers on a phone.
//!
//! A widget acquires [`QuickActions`] through
//! `ctx.capability::<QuickActionCapability>()` and sets the list.
//!
//! ```no_run
//! use flui_system::quick_actions::{QuickAction, QuickActions};
//!
//! fn offer(actions: &QuickActions, last: &str, last_id: u32) {
//!     let _ = actions.set(vec![
//!         QuickAction::new("New note", "notes:///new"),
//!         QuickAction::new(last, format!("notes:///note/{last_id}")).detail("Edited last"),
//!     ]);
//! }
//! ```
//!
//! **An action is a link.** It names a link the application declares
//! (`[package.metadata.flui.declares]`), which choosing it opens as any link the
//! system opens the application with: in the `Router` of its window while it runs,
//! in the first window's where the choice starts it. An application with no link of
//! its own is refused the handle with
//! [`NotDeclared`](flui_platform::UnsupportedReason::NotDeclared). On Windows a
//! choice reaches the application that runs through FLUI's `single-instance`
//! feature; without it each choice starts another process.
//!
//! **The system keeps the list** when the application ends, until it sets another,
//! but on macOS, where the Dock asks only an application that runs: set it at each
//! start. The list is the application's, not a window's, and the last one set wins.
//!
//! | System | Where | How many it shows |
//! |---|---|---|
//! | Windows | the menu of the taskbar button | as many as fit |
//! | macOS | the menu of the Dock tile, beside the system's own entries | all |
//! | iOS | a long press on the icon | as many as fit the screen |
//! | Android 7.1 and later | a long press on the icon | what the launcher has room for, mostly four |
//!
//! A Linux desktop and a browser read such a list from the application's desktop
//! entry or manifest alone, so both refuse the handle with
//! [`NotOnThisPlatform`](flui_platform::UnsupportedReason::NotOnThisPlatform).

use std::fmt;
use std::rc::Rc;

use flui_platform::capability::{
    AppLinks, Capability, Completion, CompletionSource, ProviderContext, Resolver,
};
use flui_platform::{SystemFailure, Unsupported};

#[cfg(any(windows, target_os = "android", all(test, not(target_arch = "wasm32"))))]
pub(crate) mod lane;

/// The quick action capability: `ctx.capability::<QuickActionCapability>()` hands
/// out [`QuickActions`].
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a capability marker has no values; it is only ever named"
)]
pub enum QuickActionCapability {}

impl Capability for QuickActionCapability {
    type Handle = QuickActions;
    const NAME: &'static str = "quick-actions";
}

/// One line of the list: what it says, and the link of the application it opens.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct QuickAction {
    /// What the line says.
    pub title: String,
    /// More about it, if anything: a second line on iOS, the tooltip on Windows, the
    /// longer label a launcher of Android shows where it has room. macOS has no place
    /// for it.
    pub detail: Option<String>,
    /// The link of the application the line opens.
    pub link: String,
}

impl QuickAction {
    /// The longest title or detail, in bytes.
    pub const MAX_TEXT_LEN: usize = 256;

    /// The longest link, in bytes.
    pub const MAX_LINK_LEN: usize = 512;

    /// An action that says `title` and opens `link`.
    #[must_use]
    pub fn new(title: impl Into<String>, link: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: None,
            link: link.into(),
        }
    }

    /// Also say `detail`.
    #[must_use]
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    fn check(&mut self, links: &AppLinks) -> Result<(), MalformedQuickAction> {
        let is_text = |text: &str| !text.chars().any(char::is_control);
        let is_line = |text: &str| {
            !text.trim().is_empty() && text.len() <= Self::MAX_TEXT_LEN && is_text(text)
        };
        if !is_line(&self.title) || !self.detail.as_deref().is_none_or(is_line) {
            return Err(MalformedQuickAction::Text);
        }
        if self.link.len() > Self::MAX_LINK_LEN
            || !is_text(&self.link)
            || !links.admit(&mut self.link)
        {
            return Err(MalformedQuickAction::Link);
        }
        Ok(())
    }
}

/// What is wrong with a list that [`QuickActions::set`] refuses before the system is
/// asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum MalformedQuickAction {
    /// A title or a detail is blank, longer than [`QuickAction::MAX_TEXT_LEN`], or
    /// holds a control character.
    #[error("a text of a quick action cannot be shown as written")]
    Text,
    /// A link is longer than [`QuickAction::MAX_LINK_LEN`], holds a control
    /// character, or is not of a URL scheme the application declares, so that
    /// choosing it would not reach the application.
    #[error("a link of a quick action does not lead to the application")]
    Link,
    /// Two actions open the same link: Android knows an action by what it opens, and
    /// keeps one the user pinned to the home screen under it.
    #[error("two quick actions open the same link")]
    SameLink,
    /// The list holds more than [`QuickActions::MAX_ACTIONS`].
    #[error("there are too many quick actions")]
    TooMany,
}

/// Why the list did not change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum QuickActionError {
    /// The list is malformed, as the [`MalformedQuickAction`] says.
    #[error("the quick actions are malformed: {0}")]
    Invalid(#[from] MalformedQuickAction),
    /// Android takes no more changes from an application behind another one for now;
    /// one made while the application is in front is taken.
    #[error("the system takes no more changes of the quick actions for now")]
    TooOften,
    /// This system has no such list; the [`Unsupported`] says why.
    #[error("the system shows no quick actions of this application: {0}")]
    Unsupported(#[from] Unsupported),
    /// The system failed in a way the handle does not name.
    #[error("the system failed: {0}")]
    Failed(#[from] SystemFailure),
}

/// What a change of the list answers.
pub type QuickActionChange = Result<(), QuickActionError>;

/// The system's list as [`QuickActions`] reaches it.
///
/// Owner-local. A list it receives is well formed, its links are the application's
/// and differ; it answers through the [`Resolver`] once the system has the list,
/// never calling back into the handle. It carries out the changes of one UI runtime
/// in the order they came.
pub trait QuickActionBackend: 'static {
    /// Show `actions` in place of the list there is; none takes it down. A system
    /// with less room leaves out the last ones.
    fn set(&self, actions: Vec<QuickAction>, answer: Resolver<QuickActionChange>);
}

/// Widget-facing quick actions of the application.
///
/// Owner-thread (`!Send`), cheap to clone. An answer settles at an owner turn after
/// the system answers, never inside the call that asked. A change whose
/// [`Completion`] is dropped is carried out all the same.
#[derive(Clone)]
pub struct QuickActions {
    backend: Rc<dyn QuickActionBackend>,
    links: AppLinks,
    completions: CompletionSource,
}

impl QuickActions {
    /// The most actions one list holds.
    pub const MAX_ACTIONS: usize = 12;

    /// A handle over `backend` for the acquisition `ctx`.
    ///
    /// # Errors
    ///
    /// Why a choice could not reach the application
    /// ([`ProviderContext::app_links`]): it declares no link of its own.
    pub fn try_new(
        backend: impl QuickActionBackend,
        ctx: &ProviderContext<'_>,
    ) -> Result<Self, Unsupported> {
        let links = ctx
            .app_links()
            .map_err(Unsupported::of::<QuickActionCapability>)?;
        Ok(Self {
            backend: Rc::new(backend),
            links,
            completions: ctx.completions().clone(),
        })
    }

    /// Show `actions`, in order, in place of the list there is.
    ///
    /// The first are the ones every system has room for. A malformed list is
    /// refused whole without asking the system ([`QuickActionError::Invalid`]).
    pub fn set(&self, mut actions: Vec<QuickAction>) -> Completion<QuickActionChange> {
        let (completion, answer) = self.completions.pending();
        match self.check(&mut actions) {
            Ok(()) => self.backend.set(actions, answer),
            // The owner retiring first leaves nothing waiting for the answer.
            Err(malformed) => drop(answer.resolve(Err(malformed.into()))),
        }
        completion
    }

    /// Take the list down.
    pub fn clear(&self) -> Completion<QuickActionChange> {
        self.set(Vec::new())
    }

    fn check(&self, actions: &mut [QuickAction]) -> Result<(), MalformedQuickAction> {
        if actions.len() > Self::MAX_ACTIONS {
            return Err(MalformedQuickAction::TooMany);
        }
        for index in 0..actions.len() {
            let (before, rest) = actions.split_at_mut(index);
            let action = &mut rest[0];
            action.check(&self.links)?;
            if before.iter().any(|other| other.link == action.link) {
                return Err(MalformedQuickAction::SameLink);
            }
        }
        Ok(())
    }
}

impl fmt::Debug for QuickActions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QuickActions").finish_non_exhaustive()
    }
}
