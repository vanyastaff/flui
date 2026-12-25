//! Notifications over the `Notification` portal.
//!
//! The desktop shows them under the application's id, and a press asks the
//! application itself for [`OPEN_LINK_ACTION`]: an action whose name begins
//! with `app.` is activated on the application's own bus name
//! (`org.freedesktop.Application.ActivateAction`), which the host serves, so
//! nothing here listens and a press after this UI runtime retired is heard
//! too. The portal asks the user for nothing and says nothing of a desktop
//! where they turned the notifications off.

use std::sync::Arc;

use flui_platform::OPEN_LINK_ACTION;
use zbus::Variant;

use super::{Bus, Interface, PortalError, Vardict, request};
use crate::notifications::lane::NotificationCentre;
use crate::notifications::{
    Notification, NotificationChange, NotificationError, NotificationId, NotificationPermission,
    PermissionAnswer,
};

const INTERFACE: Interface = Interface::new("org.freedesktop.portal.Notification", 1);

/// The desktop's notifications over one connection to the bus.
pub(super) struct PortalNotifications(Arc<Bus>);

impl PortalNotifications {
    pub(super) fn new(bus: Arc<Bus>) -> Self {
        Self(bus)
    }
}

impl NotificationCentre for PortalNotifications {
    async fn post(&self, id: &NotificationId, notification: Notification) -> NotificationChange {
        call(
            &self.0,
            "AddNotification",
            &(id.as_str(), shown(notification)),
        )
        .await
        .map_err(refused)
    }

    async fn withdraw(&self, id: &NotificationId) -> NotificationChange {
        call(&self.0, "RemoveNotification", &(id.as_str(),))
            .await
            .map_err(refused)
    }

    async fn permission(&self) -> PermissionAnswer {
        let desktop = self.0.desktop().await.map_err(refused)?;
        desktop.require(INTERFACE).await.map_err(refused)?;
        Ok(NotificationPermission::Granted)
    }
}

/// Call `method` of the notification portal, which answers nothing.
async fn call<B>(bus: &Bus, method: &'static str, body: &B) -> Result<(), PortalError>
where
    B: serde::Serialize + zbus::DynamicType + Sync,
{
    let desktop = bus.desktop().await?;
    desktop.require(INTERFACE).await?;
    desktop
        .connection
        .call_method(
            Some(desktop.owner.as_str()),
            request::PATH,
            Some(INTERFACE.name),
            method,
            body,
        )
        .await?;
    Ok(())
}

/// `notification` as the portal takes it.
fn shown(notification: Notification) -> Vardict<&'static str, Variant<'static>> {
    let action = || Variant::from(format!("app.{OPEN_LINK_ACTION}"));
    let mut shown = Vardict::from([
        ("title", Variant::from(notification.title)),
        ("default-action", action()),
        ("default-action-target", Variant::from(notification.link)),
    ]);
    if let Some(body) = notification.body {
        shown.insert("body", Variant::from(body));
    }
    if !notification.buttons.is_empty() {
        let buttons: Vec<_> = notification
            .buttons
            .into_iter()
            .map(|button| {
                Vardict::from([
                    ("label", Variant::from(button.label)),
                    ("action", action()),
                    ("target", Variant::from(button.link)),
                ])
            })
            .collect();
        shown.insert("buttons", Variant::from(buttons));
    }
    shown
}

fn refused(error: PortalError) -> NotificationError {
    match error {
        PortalError::Unsupported(unsupported) => unsupported.into(),
        PortalError::Failed(failure) => failure.into(),
    }
}
