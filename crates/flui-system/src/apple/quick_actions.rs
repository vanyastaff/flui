//! The quick actions on Apple's systems: in the Dock menu, which the host answers the
//! Dock with (ADR-0563 §3), and on the icon of an iPhone or iPad.

#[cfg(target_os = "macos")]
pub(crate) use dock::DockActions;
#[cfg(target_os = "ios")]
pub(crate) use icon::IconActions;

#[cfg(target_os = "macos")]
mod dock {
    use flui_platform::capability::{DockEntry, DockMenu, Resolver};

    use crate::quick_actions::{QuickAction, QuickActionBackend, QuickActionChange};

    /// The application's part of its Dock menu, which has no place for a detail.
    pub(crate) struct DockActions(pub(crate) DockMenu);

    impl QuickActionBackend for DockActions {
        fn set(&self, actions: Vec<QuickAction>, answer: Resolver<QuickActionChange>) {
            let entries = actions.into_iter();
            self.0
                .set(entries.map(|action| DockEntry::new(action.title, action.link)));
            // The owner retiring first leaves nothing waiting for the answer.
            let _ = answer.resolve(Ok(()));
        }
    }
}

#[cfg(target_os = "ios")]
mod icon {
    use flui_platform::capability::Resolver;
    use objc2::rc::Retained;
    use objc2::{AnyThread as _, MainThreadMarker};
    use objc2_foundation::{NSArray, NSString};
    use objc2_ui_kit::{
        UIApplication, UIApplicationShortcutItem, UIMutableApplicationShortcutItem,
    };

    use crate::quick_actions::{QuickAction, QuickActionBackend, QuickActionChange};

    /// The quick actions of the application's icon. The system shows as many as fit
    /// and keeps them until the next list.
    pub(crate) struct IconActions(pub(crate) MainThreadMarker);

    impl QuickActionBackend for IconActions {
        fn set(&self, actions: Vec<QuickAction>, answer: Resolver<QuickActionChange>) {
            let items = actions.iter().map(item).collect::<Vec<_>>();
            UIApplication::sharedApplication(self.0)
                .setShortcutItems(Some(&NSArray::from_retained_slice(&items)));
            // The owner retiring first leaves nothing waiting for the answer.
            let _ = answer.resolve(Ok(()));
        }
    }

    /// The system's item for `action`: its type is the link, which the host opens
    /// when the item is chosen.
    fn item(action: &QuickAction) -> Retained<UIApplicationShortcutItem> {
        let item = UIMutableApplicationShortcutItem::initWithType_localizedTitle(
            UIMutableApplicationShortcutItem::alloc(),
            &NSString::from_str(&action.link),
            &NSString::from_str(&action.title),
        );
        let detail = action.detail.as_deref().map(NSString::from_str);
        item.setLocalizedSubtitle(detail.as_deref());
        Retained::into_super(item)
    }
}
