//! Notifications as Windows' toasts.
//!
//! A press launches the link of what was pressed
//! (`activationType="protocol"`), as a link on a page does, so it needs no COM
//! server and starts an application that ended. Windows opens a scheme with
//! the application that registered it (a release build does so by itself, a
//! development build when asked to: ADR-0307 §4).
//!
//! An application without a package is known to the toasts by its id, under
//! which its name is written to the user's registry
//! (`Software\Classes\AppUserModelId`). An uninstaller removes it together with
//! the schemes.

use flui_foundation::AppId;
use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{
    NotificationSetting, ToastNotification, ToastNotificationManager, ToastNotifier,
};
use windows::Win32::Foundation::ERROR_NOT_FOUND;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
use windows::core::{HSTRING, PCWSTR, w};

use super::autostart::runs_packaged;
use super::threads::{Apartment, ApartmentKind};
use super::{failure, wide};
use crate::notifications::lane::NotificationCentre;
use crate::notifications::{
    Notification, NotificationChange, NotificationError, NotificationId, NotificationPermission,
    PermissionAnswer,
};

/// The group every notification of the application is in: Windows takes one
/// down by its tag and group.
const GROUP: &str = "flui";

/// The application's toasts, on the thread that made them.
pub(super) struct Toasts {
    app: AppId,
    name: String,
    /// Held for the WinRT calls of the thread.
    _apartment: Apartment,
}

impl Toasts {
    /// The toasts of `app`, shown as `name`'s where it has no package.
    pub(super) fn new(app: AppId, name: String) -> Self {
        Self {
            app,
            name,
            _apartment: Apartment::enter_kind(ApartmentKind::MultiThreaded),
        }
    }

    /// What shows the application's toasts; a package has one of its own.
    fn notifier(&self) -> windows::core::Result<ToastNotifier> {
        if runs_packaged() {
            return ToastNotificationManager::CreateToastNotifier();
        }
        ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(self.app.as_str()))
    }

    /// Name the application to the user in its toasts and in the settings,
    /// where it has no package that does.
    fn write_name(&self) -> windows::core::Result<()> {
        if runs_packaged() {
            return Ok(());
        }
        let key = wide(format!(
            r"Software\Classes\AppUserModelId\{}",
            self.app.as_str()
        ));
        let name = wide(self.name.replace('\0', ""));
        let bytes = u32::try_from(name.len() * 2).expect("BUG: a name is short");
        // SAFETY: the key and the value's name are NUL-terminated and `name`
        // holds `bytes` bytes, its NUL included; the call reads them and keeps
        // none.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                w!("DisplayName"),
                REG_SZ.0,
                Some(name.as_ptr().cast()),
                bytes,
            )
        }
        .ok()
    }
}

/// Whether the user lets `notifier` show its toasts.
fn setting(notifier: &ToastNotifier) -> PermissionAnswer {
    match notifier.Setting() {
        Ok(NotificationSetting::Enabled) => Ok(NotificationPermission::Granted),
        Ok(_) => Ok(NotificationPermission::Denied),
        // An application that showed none yet has no setting yet.
        Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => {
            Ok(NotificationPermission::Granted)
        }
        Err(error) => Err(failed(&error)),
    }
}

fn failed(error: &windows::core::Error) -> NotificationError {
    NotificationError::Failed(failure(error))
}

impl NotificationCentre for Toasts {
    async fn post(&self, id: &NotificationId, notification: Notification) -> NotificationChange {
        let xml = toast(&notification);
        self.write_name().map_err(|error| failed(&error))?;
        let notifier = self.notifier().map_err(|error| failed(&error))?;
        if setting(&notifier)? != NotificationPermission::Granted {
            return Err(NotificationError::Denied);
        }
        let show = || {
            let document = XmlDocument::new()?;
            document.LoadXml(&HSTRING::from(xml))?;
            let toast = ToastNotification::CreateToastNotification(&document)?;
            toast.SetTag(&HSTRING::from(tag(id)))?;
            toast.SetGroup(&HSTRING::from(GROUP))?;
            notifier.Show(&toast)
        };
        show().map_err(|error| failed(&error))
    }

    async fn withdraw(&self, id: &NotificationId) -> NotificationChange {
        let remove = || {
            let history = ToastNotificationManager::History()?;
            let (tag, group) = (HSTRING::from(tag(id)), HSTRING::from(GROUP));
            if runs_packaged() {
                history.RemoveGroupedTag(&tag, &group)
            } else {
                let app = HSTRING::from(self.app.as_str());
                history.RemoveGroupedTagWithId(&tag, &group, &app)
            }
        };
        match remove() {
            // One that is not shown is down already.
            Err(error) if error.code() != ERROR_NOT_FOUND.to_hresult() => Err(failed(&error)),
            _ => Ok(()),
        }
    }

    async fn permission(&self) -> PermissionAnswer {
        setting(&self.notifier().map_err(|error| failed(&error))?)
    }
}

/// `id` as a toast's tag, which older Windows 10 cuts at 16 characters: its
/// FNV-1a hash, the same in every version of the application, so a run takes
/// down what an earlier one posted.
fn tag(id: &NotificationId) -> String {
    let hash = id
        .as_str()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("{hash:016x}")
}

/// `notification` as a toast's XML.
fn toast(notification: &Notification) -> String {
    use std::fmt::Write as _;

    let mut xml = format!(
        r#"<toast activationType="protocol" launch="{}"><visual><binding template="ToastGeneric"><text>{}</text>"#,
        escaped(&notification.link),
        escaped(&notification.title)
    );
    if let Some(body) = &notification.body {
        let _ = write!(xml, "<text>{}</text>", escaped(body));
    }
    xml.push_str("</binding></visual>");
    if !notification.buttons.is_empty() {
        xml.push_str("<actions>");
        for button in &notification.buttons {
            let _ = write!(
                xml,
                r#"<action activationType="protocol" content="{}" arguments="{}"/>"#,
                escaped(&button.label),
                escaped(&button.link)
            );
        }
        xml.push_str("</actions>");
    }
    xml.push_str("</toast>");
    xml
}

/// `text` as XML holds it, in an element or an attribute.
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            _ => escaped.push(character),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::{tag, toast};
    use crate::notifications::{Notification, NotificationId};

    /// Text from outside the application stays text: none of it ends an
    /// element or an attribute.
    #[test]
    fn a_toast_shows_the_texts_as_written_and_opens_the_links() {
        let shown = Notification::new("<b>Ada & \"Bob\"</b>", "myapp:///chat?a=1&b=2")
            .body("one\ntwo")
            .button("\"/><action", "myapp:///read");
        assert_eq!(
            toast(&shown),
            concat!(
                r#"<toast activationType="protocol" launch="myapp:///chat?a=1&amp;b=2">"#,
                r#"<visual><binding template="ToastGeneric">"#,
                "<text>&lt;b&gt;Ada &amp; &quot;Bob&quot;&lt;/b&gt;</text>",
                "<text>one\ntwo</text></binding></visual>",
                r#"<actions><action activationType="protocol" content="&quot;/&gt;&lt;action" "#,
                r#"arguments="myapp:///read"/></actions></toast>"#,
            )
        );
        assert_eq!(
            toast(&Notification::new("a", "myapp:///")),
            concat!(
                r#"<toast activationType="protocol" launch="myapp:///"><visual>"#,
                r#"<binding template="ToastGeneric"><text>a</text></binding></visual></toast>"#,
            )
        );
    }

    /// The XML around the texts of a notification that offers everything it
    /// may fits beside the longest texts into the 5 KiB of a toast.
    #[test]
    fn the_longest_notification_fits_into_a_toast() {
        let mut empty = Notification::new("", "").body("");
        for _ in 0..Notification::MAX_BUTTONS {
            empty = empty.button("", "");
        }
        assert!(toast(&empty).len() + Notification::MAX_LEN <= 5 * 1024);
    }

    /// A tag is the published FNV-1a hash of the id, so it stays the same from
    /// one version of the application to the next.
    #[test]
    fn an_id_has_one_tag_in_every_version() {
        let tags = ["a", "foobar"].map(|id| tag(&NotificationId::from_static(id)));
        assert_eq!(tags, ["af63dc4c8601ec8c", "85944171f73967e8"]);
    }
}
