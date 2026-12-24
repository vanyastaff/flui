//! A simulated system's notifications: [`ScriptedNotifications`] shows them in
//! memory, and the test presses them as the user would.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::capability::{AppLinkRefused, AppLinks, ProviderContext, Resolver};

use crate::notifications::{
    Notification, NotificationBackend, NotificationChange, NotificationError, NotificationId,
    NotificationPermission, PermissionAnswer,
};

/// Notifications whose system is a list in memory, which answers at the
/// owner's next turn, and whose user is the test. Cheap to clone; clones share
/// the list and the user.
#[derive(Clone, Debug)]
pub struct ScriptedNotifications(Rc<System>);

#[derive(Debug)]
struct System {
    /// What is shown, the newest last.
    shown: RefCell<Vec<(NotificationId, Notification)>>,
    permission: Cell<NotificationPermission>,
    /// What the user answers when they are asked.
    answer: Cell<NotificationPermission>,
    links: RefCell<Option<AppLinks>>,
}

impl Default for ScriptedNotifications {
    fn default() -> Self {
        Self(Rc::new(System {
            shown: RefCell::default(),
            permission: Cell::new(NotificationPermission::Granted),
            answer: Cell::new(NotificationPermission::Granted),
            links: RefCell::default(),
        }))
    }
}

impl ScriptedNotifications {
    /// What is shown, the newest last.
    #[must_use]
    pub fn shown(&self) -> Vec<(NotificationId, Notification)> {
        self.0.shown.borrow().clone()
    }

    /// The user was never asked, and says `answer` when they are.
    pub fn answer_when_asked(&self, answer: NotificationPermission) {
        self.0.permission.set(NotificationPermission::NotAsked);
        self.0.answer.set(answer);
    }

    /// The user presses the notification `id`, which opens its link and goes;
    /// whether the application took the link. Where too many links wait for the
    /// application's turn, the notification stays.
    pub fn press(&self, id: &NotificationId) -> bool {
        self.open(id, |notification| Some(notification.link.clone()))
    }

    /// The user presses the button `button` of the notification `id`, counted
    /// from 0, as [`press`](Self::press) does.
    pub fn press_button(&self, id: &NotificationId, button: usize) -> bool {
        self.open(id, |notification| {
            let button = notification.buttons.get(button)?;
            Some(button.link.clone())
        })
    }

    fn open(
        &self,
        id: &NotificationId,
        link: impl FnOnce(&Notification) -> Option<String>,
    ) -> bool {
        let shown = self.shown();
        let pressed = shown.iter().find(|(shown, _)| shown == id);
        let Some(link) = pressed.and_then(|(_, notification)| link(notification)) else {
            return false;
        };
        let links = self.0.links.borrow().clone();
        // An application that ended is not started again by a test's press.
        let opened = links.map(|links| links.open(link));
        if opened == Some(Err(AppLinkRefused::Full)) {
            return false;
        }
        self.take_down(id);
        opened == Some(Ok(()))
    }

    fn take_down(&self, id: &NotificationId) {
        self.0.shown.borrow_mut().retain(|(shown, _)| shown != id);
    }

    /// These notifications for the application of `ctx`, whose links a press
    /// opens.
    pub(super) fn of(&self, ctx: &ProviderContext<'_>) -> Self {
        self.0.links.replace(ctx.app_links().ok());
        self.clone()
    }
}

impl NotificationBackend for ScriptedNotifications {
    fn post(
        &self,
        id: NotificationId,
        notification: Notification,
        answer: Resolver<NotificationChange>,
    ) {
        let answered = if self.0.permission.get() == NotificationPermission::Granted {
            self.take_down(&id);
            self.0.shown.borrow_mut().push((id, notification));
            Ok(())
        } else {
            Err(NotificationError::Denied)
        };
        // A retired owner has nobody left to answer.
        let _ = answer.resolve(answered);
    }

    fn withdraw(&self, id: NotificationId, answer: Resolver<NotificationChange>) {
        self.take_down(&id);
        let _ = answer.resolve(Ok(()));
    }

    fn permission(&self, answer: Resolver<PermissionAnswer>) {
        let _ = answer.resolve(Ok(self.0.permission.get()));
    }

    fn ask(&self, answer: Resolver<PermissionAnswer>) {
        if self.0.permission.get() == NotificationPermission::NotAsked {
            self.0.permission.set(self.0.answer.get());
        }
        self.permission(answer);
    }
}
